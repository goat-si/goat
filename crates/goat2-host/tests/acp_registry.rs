//! ACP registry agents through the host's command path, offline: v1 `server.searchAcpRegistry`,
//! `server.prepareAcpRegistryAgent`, `server.acceptAcpRegistryUrlAuth` (ws.ts:2062-2088) and the
//! `acpRegistry` driver. The registry index is served from memory, v1's fake npm
//! (`goat2-engine-acp/src/registry/testing/npm.fixture.sh`) installs the agent, and the installed
//! command runs the mock ACP agent (`goat2-host-acp-mock-agent`). Waits await the host's own
//! subscriptions (providers list, thread lines); nothing sleeps or polls.
#![cfg(unix)]

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use goat2_contracts::{
    ClientFrame, LogEvent, ModelSelection, ProviderAuthPhase, RunOutcome, ServerProviderEntry,
    ServerProviderState, ThreadId, ThreadKind,
};
use goat2_engine_acp::registry::index::cache::RegistryFetch;
use goat2_engine_acp::registry::install::ByteStream;
use goat2_engine_acp::registry::{ArchiveDownload, CatalogOptions, HostContext};
use goat2_host::api::{CommandValue, ThreadLive, WsHost};
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::acp::RegistrySource;
use goat2_host::engine::fake::{FakeEngine, FakeScript};
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;
use serde_json::{Value, json};

const REGISTRY_URL: &str = "https://registry.test/registry.json";
const NPM_FIXTURE: &str =
    include_str!("../../goat2-engine-acp/src/registry/testing/npm.fixture.sh");
const MOCK_AGENT: &str = env!("CARGO_BIN_EXE_goat2-host-acp-mock-agent");

/// The registry index, answered from memory for v1's index URL.
struct Index(String);
#[async_trait]
impl RegistryFetch for Index {
    async fn fetch(&self, url: &str) -> Result<Vec<u8>, String> {
        if url == REGISTRY_URL {
            Ok(self.0.clone().into_bytes())
        } else {
            Err(format!("Could not fetch ACP Registry index from {url}."))
        }
    }
}

/// No archive downloads: every agent here is an npm package.
struct NoDownloads;
#[async_trait]
impl ArchiveDownload for NoDownloads {
    async fn open(&self, _url: &str) -> Result<ByteStream, String> {
        Err("offline".into())
    }
}

fn npx_agent(id: &str, name: &str) -> Value {
    json!({"id": id, "name": name, "version": "1.2.3", "description": "ACP Registry test agent",
           "authors": ["Example"], "distribution": {"npx": {"package": "@example/acp@1.2.3"}}})
}

fn index() -> String {
    json!({"version": "1.0.0", "agents": [
        npx_agent("example-agent", "Example Agent"),
        npx_agent("second-agent", "Second Agent"),
        // uv is not on the PATH: v1 leaves the agent out of search (AcpRegistrySupport.ts:1490-1499).
        {"id": "uv-agent", "name": "Uv Agent", "version": "0.1.0", "description": "Python agent",
         "distribution": {"uvx": {"package": "fast-agent-acp==0.10.1"}}},
    ]})
    .to_string()
}

fn executable(path: &Path, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, body).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

struct Setup {
    /// The first providers list the host published.
    first_list: Vec<ServerProviderEntry>,
    host: Host,
    data: PathBuf,
    npm_log: PathBuf,
    _dir: tempfile::TempDir,
}

/// A host with the fake engine as Codex and the registry source on the fake index and npm. The
/// agent npm installs is the mock agent run with `scenario` (plus MCP over ACP, which needs no bridge binary).
async fn setup(scenario: &[(&str, String)]) -> Setup {
    setup_with(scenario, None).await
}

/// [setup] with registry agent `listed` installed and its instance (`acp-<id>`) saved before
/// the host starts, as after a restart: its first probe is part of the first list.
async fn setup_with(scenario: &[(&str, String)], listed: Option<&str>) -> Setup {
    setup_with_host_env(scenario, listed, &[]).await
}

/// [setup_with] with these variables added to the registry's host environment (what a
/// registry agent inherits).
async fn setup_with_host_env(
    scenario: &[(&str, String)],
    listed: Option<&str>,
    host_env: &[(&str, &str)],
) -> Setup {
    setup_with_mcp_url(scenario, listed, host_env, None).await
}

async fn setup_with_mcp_url(
    scenario: &[(&str, String)],
    listed: Option<&str>,
    host_env: &[(&str, &str)],
    mcp_url: Option<String>,
) -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let data = root.join("data");
    std::fs::create_dir_all(&data).unwrap();
    let agent = root.join("agent.sh");
    let mut script = String::from("#!/bin/sh\nexport GOAT_ACP_MCP_ACP=1\n");
    for (name, value) in scenario {
        script.push_str(&format!("export {name}='{value}'\n"));
    }
    script.push_str(&format!("exec '{MOCK_AGENT}' \"$@\"\n"));
    executable(&agent, &script);
    // v1's fake npm, installing the agent above as the package's command.
    let installs = NPM_FIXTURE.replace(
        r#"printf '#!/bin/sh\n' > "$executable""#,
        r#"cp "$FAKE_NPM_AGENT" "$executable""#,
    );
    assert_ne!(installs, NPM_FIXTURE, "the fixture's install line moved");
    let toolchain = root.join("fake-node/bin");
    executable(&toolchain.join("npm"), &installs);
    let npm_log = root.join("npm.log");
    std::fs::write(&npm_log, "").unwrap();
    let path = |p: &Path| p.display().to_string();
    let environment: std::collections::BTreeMap<String, String> = [
        ("PATH", format!("{}:/usr/bin:/bin", path(&toolchain))),
        ("FAKE_NPM_LOG", path(&npm_log)),
        ("FAKE_NPM_PREFIX", path(&root.join("external-npm-global"))),
        ("FAKE_NPM_AGENT", path(&agent)),
        (
            "FAKE_NPM_MANIFEST",
            json!({"name": "@example/acp", "version": "1.2.3", "bin": {"example-agent": "dist/cli.js"}})
                .to_string(),
        ),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_owned(), v))
    .chain(host_env.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())))
    .collect();
    let current = HostContext::current();
    let registry = RegistrySource::with_transports(
        &data,
        CatalogOptions {
            registry_url: Some(REGISTRY_URL.into()),
            ..CatalogOptions::under(&data)
        },
        Arc::new(Index(index())),
        Arc::new(NoDownloads),
        HostContext {
            environment,
            ..current
        },
    );
    if let Some(agent) = listed {
        registry.prepare(agent.into()).await.unwrap();
        std::fs::write(
            data.join("provider-instances.json"),
            json!([{"instanceId": format!("acp-{agent}"), "driver": "acpRegistry",
                    "acpAgentId": agent, "enabled": true}])
            .to_string(),
        )
        .unwrap();
    }
    let (store, _) = LaneAStore::open(&data).unwrap();
    let host = Host::open_with_factories(
        HostOptions::new(data.clone(), 1, "ui-token".into(), path(&root)),
        Arc::new(store),
        std::collections::BTreeMap::from([(
            "codex".to_owned(),
            Arc::new(FakeEngine::new(FakeScript::default()))
                as Arc<dyn goat2_host::engine::EngineFactory>,
        )]),
        StallRecorder::open(&data).unwrap(),
    )
    .unwrap();
    host.set_mcp_url(mcp_url.unwrap_or_else(|| "http://127.0.0.1:1/mcp".into()));
    host.set_acp_registry(registry);
    host.start(&[]).await.unwrap();
    // The first list (every instance probed once), as the first subscription asks for it.
    let mut list = host.watch_providers();
    command(&host, refresh(None)).await;
    let first_list = list
        .wait_for(Option::is_some)
        .await
        .unwrap()
        .clone()
        .unwrap();
    Setup {
        first_list,
        host,
        data,
        npm_log,
        _dir: dir,
    }
}

async fn command(host: &Host, frame: ClientFrame) -> CommandValue {
    host.command(frame).await.unwrap()
}

fn key() -> String {
    format!("k-{}", uuid_like())
}

fn uuid_like() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

fn refresh(instance: Option<&str>) -> ClientFrame {
    ClientFrame::RefreshProviders {
        cwd: None,
        req_id: "r".into(),
        client_request_id: key(),
        instance_id: instance.map(Into::into),
        refresh_models: None,
        machine: None,
    }
}

fn search(query: &str) -> ClientFrame {
    ClientFrame::SearchAcpRegistry {
        machine: None,
        req_id: "r".into(),
        client_request_id: key(),
        query: query.into(),
        limit: Some(20),
    }
}

fn prepare(agent_id: &str) -> ClientFrame {
    ClientFrame::PrepareAcpRegistryAgent {
        machine: None,
        req_id: "r".into(),
        client_request_id: key(),
        agent_id: agent_id.into(),
    }
}

/// What the UI sends after a prepare (apps/web/src/providers/Catalog.tsx: `acp-<agentId>`).
fn add_agent(agent_id: &str) -> ClientFrame {
    ClientFrame::SetProviderInstance {
        req_id: "r".into(),
        client_request_id: key(),
        instance_id: format!("acp-{agent_id}").into(),
        driver: "acpRegistry".into(),
        acp_agent_id: Some(agent_id.into()),
        enabled: true,
        display_name: None,
        config: Default::default(),
        environment: Vec::new(),
        create_only: false,
        machine: None,
    }
}

fn accept(instance: &str, elicitation_id: &str) -> ClientFrame {
    ClientFrame::AcceptAcpRegistryUrlAuth {
        machine: None,
        req_id: "r".into(),
        client_request_id: key(),
        instance_id: instance.into(),
        elicitation_id: elicitation_id.into(),
    }
}

/// [add_agent] with these instance environment variables (v1 `EnvironmentPatch`, kept in the
/// host's secrets file), as a person sets them in the provider's settings.
fn add_agent_with_env(agent_id: &str, environment: &[(&str, &str)]) -> ClientFrame {
    let ClientFrame::SetProviderInstance {
        req_id,
        client_request_id,
        instance_id,
        driver,
        acp_agent_id,
        enabled,
        display_name,
        config,
        ..
    } = add_agent(agent_id)
    else {
        unreachable!()
    };
    ClientFrame::SetProviderInstance {
        req_id,
        client_request_id,
        instance_id,
        driver,
        acp_agent_id,
        enabled,
        display_name,
        config,
        environment: environment
            .iter()
            .map(|(name, value)| goat2_contracts::ProviderEnvironmentPatch {
                name: (*name).to_owned(),
                value: Some((*value).to_owned()),
                sensitive: Some(true),
            })
            .collect(),
        create_only: false,
        machine: None,
    }
}

/// The instance's row once `pred` holds for it (awaits list changes).
async fn row(
    host: &Host,
    instance: &str,
    pred: impl Fn(&ServerProviderEntry) -> bool,
) -> ServerProviderEntry {
    let mut list = host.watch_providers();
    let find = |list: &goat2_host::providers::ProviderList| {
        list.as_ref()?
            .iter()
            .find(|e| e.instance_id.as_str() == instance && pred(e))
            .cloned()
    };
    let found = list.wait_for(|l| find(l).is_some()).await.unwrap();
    find(&found).unwrap()
}

/// A checked row: neither the "Checking" placeholder nor a probe still waiting.
fn checked(e: &ServerProviderEntry) -> bool {
    e.probe.message.as_deref() != Some("Checking status…")
}

/// A row whose probe ended: not checked yet, nor waiting for the person's sign-in consent.
fn settled(e: &ServerProviderEntry) -> bool {
    checked(e) && e.probe.message.as_deref() != Some("Checking ACP Registry agent readiness...")
}

fn events(host: &Host, id: &ThreadId) -> Vec<LogEvent> {
    host.store()
        .read_after(id, 0)
        .unwrap()
        .into_iter()
        .map(|l| l.event)
        .collect()
}

/// The first log event of the thread for which `pred` holds (subscribed before the log is read).
async fn until(host: &Host, id: &ThreadId, pred: impl Fn(&LogEvent) -> bool) -> LogEvent {
    let (mut live, _) = host.watch_thread(id);
    loop {
        if let Some(found) = events(host, id).into_iter().find(&pred) {
            return found;
        }
        loop {
            match live.recv().await {
                Ok(ThreadLive::Line(line)) if pred(&line.event) => return line.event.clone(),
                Ok(_) => continue,
                // Missed lines are on disk: read the log again.
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => break,
                Err(closed) => panic!("thread subscription ended: {closed}"),
            }
        }
    }
}

async fn start_thread(host: &Host, instance: &str, text: &str) -> ThreadId {
    command(
        host,
        ClientFrame::StartThread {
            additional_workspace_roots: None,
            context_records: None,
            interaction_mode: None,
            attachments: None,
            machine: None,
            req_id: "r".into(),
            client_request_id: key(),
            kind: ThreadKind::User,
            title: Some("registry".into()),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            model_selection: Some(ModelSelection {
                instance_id: instance.into(),
                model: "mock-default".into(),
                options: None,
            }),
            runtime_mode: None,
            cwd: None,
            text: Some(text.into()),
            mode: None,
            workspace_strategy: None,
            project_id: None,
        },
    )
    .await
    .thread_id
    .unwrap()
}

#[tokio::test]
async fn real_acp_session_can_discover_and_call_screen() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let s = setup_with_mcp_url(
        &[
            ("GOAT_ACP_EMIT_MCP_OVER_ACP", "1".into()),
            ("GOAT_ACP_MCP_SCREEN_TEST", "1".into()),
        ],
        None,
        &[],
        Some(format!("http://{addr}/mcp")),
    )
    .await;
    let router = goat2_host::mcp::router(Arc::new(goat2_host_mcp_dispatch::McpSurface(
        s.host.clone(),
    )));
    tokio::spawn(axum::serve(listener, router).into_future());
    command(&s.host, prepare("example-agent")).await;
    command(&s.host, add_agent("example-agent")).await;
    row(&s.host, "acp-example-agent", checked).await;
    let thread = start_thread(&s.host, "acp-example-agent", "go").await;
    tokio::time::timeout(
        std::time::Duration::from_secs(10),
        until(&s.host, &thread, |e| matches!(e, LogEvent::RunFinished(_))),
    )
    .await
    .unwrap();
    let text = assistant_text(&s.host, &thread);
    assert!(
        text.contains("goat_describe,goat_call,goat_screen_run"),
        "{text}"
    );
    assert!(
        !text.contains("screen result: screen_engine_not_ready"),
        "{text}"
    );
    assert!(text.contains("\"type\":\"screen_cell\""), "{text}");
}

fn assistant_text(host: &Host, id: &ThreadId) -> String {
    serde_json::to_string(&events(host, id)).unwrap()
}

#[tokio::test]
async fn search_lists_compatible_registry_agents() {
    let s = setup(&[]).await;
    let found = command(&s.host, search("")).await.registry_search.unwrap();
    let ids: Vec<&str> = found.agents.iter().map(|a| a.id.as_str()).collect();
    // v1 order: rank, then name; the uvx agent is left out without uv.
    assert_eq!(ids, ["example-agent", "second-agent"]);
    let first = &found.agents[0];
    assert_eq!(first.name, "Example Agent");
    assert_eq!(first.version, "1.2.3");
    assert_eq!(
        serde_json::to_value(&first.distribution).unwrap(),
        json!("npx")
    );
    let found = command(&s.host, search("second"))
        .await
        .registry_search
        .unwrap();
    assert_eq!(found.agents.len(), 1);
    assert_eq!(found.agents[0].id, "second-agent");
    // v1 AcpRegistrySearchInput: a query over 120 characters is refused.
    let long = s.host.command(search(&"x".repeat(121))).await.unwrap_err();
    assert_eq!(
        long.reason,
        goat2_host::api::Reason::InvalidRequest.as_str()
    );
}

#[tokio::test]
async fn prepare_installs_an_agent_and_refuses_unknown_ones() {
    let s = setup(&[]).await;
    let prepared = command(&s.host, prepare("example-agent"))
        .await
        .registry_prepare
        .unwrap();
    assert_eq!(
        serde_json::to_value(&prepared).unwrap(),
        json!({"agentId": "example-agent", "version": "1.2.3", "distribution": "npx", "prepared": true})
    );
    let npm = std::fs::read_to_string(&s.npm_log).unwrap();
    assert!(npm.contains("install --global"), "{npm}");
    assert!(
        s.data
            .join("tools/example-agent/1.2.3/npm/bin/example-agent")
            .exists()
    );
    // v1 AcpRegistrySupport.ts:1446-1458.
    let unknown = s.host.command(prepare("nope")).await.unwrap_err();
    assert_eq!(
        unknown.reason,
        goat2_host::api::Reason::ProviderNotFound.as_str()
    );
    assert_eq!(
        unknown.message,
        "ACP Registry does not contain agent 'nope'."
    );
}

#[tokio::test]
async fn a_registry_instance_probes_and_runs_a_turn() {
    let s = setup(&[(
        "GOAT_ACP_PROMPT_RESPONSE_TEXT",
        "hello from the registry agent".into(),
    )])
    .await;
    command(&s.host, prepare("example-agent")).await;
    command(&s.host, add_agent("example-agent")).await;
    let ready = row(&s.host, "acp-example-agent", checked).await;
    assert_eq!(ready.driver, "acpRegistry");
    assert_eq!(ready.acp_agent_id.as_deref(), Some("example-agent"));
    assert_eq!(
        ready.probe.status,
        ServerProviderState::Ready,
        "{:?}",
        ready.probe
    );
    assert!(ready.probe.installed);
    assert_eq!(ready.probe.version.as_deref(), Some("1.2.3"));

    let thread = start_thread(&s.host, "acp-example-agent", "hi").await;
    let finished = until(&s.host, &thread, |e| matches!(e, LogEvent::RunFinished(_))).await;
    let LogEvent::RunFinished(finished) = finished else {
        unreachable!()
    };
    assert_eq!(finished.outcome, RunOutcome::Completed, "{finished:?}");
    assert!(
        assistant_text(&s.host, &thread).contains("hello from the registry agent"),
        "{:?}",
        events(&s.host, &thread)
    );
}

#[tokio::test]
async fn unknown_and_unprepared_agents_show_v1_messages() {
    let s = setup(&[]).await;
    command(&s.host, add_agent("second-agent")).await;
    let unprepared = row(&s.host, "acp-second-agent", checked).await;
    assert!(!unprepared.probe.installed);
    assert_eq!(unprepared.probe.status, ServerProviderState::Warning);
    assert_eq!(
        unprepared.probe.message.as_deref(),
        Some("ACP Registry agent 'second-agent' has not been prepared on this environment.")
    );
    command(&s.host, add_agent("nope")).await;
    let unknown = row(&s.host, "acp-nope", checked).await;
    assert_eq!(unknown.probe.status, ServerProviderState::Error);
    assert_eq!(
        unknown.probe.message.as_deref(),
        Some("ACP Registry does not contain agent 'nope'.")
    );
    // Never ready, and nothing to sign in to.
    assert!(!unknown.setup.as_ref().unwrap().can_authenticate);
    assert!(unknown.auth_flow.is_none());
    assert!(!unprepared.setup.as_ref().unwrap().can_authenticate);
    // An acpRegistry instance must name its agent.
    let mut nameless = add_agent("x");
    if let ClientFrame::SetProviderInstance { acp_agent_id, .. } = &mut nameless {
        *acp_agent_id = None;
    }
    let refused = s.host.command(nameless).await.unwrap_err();
    assert_eq!(
        refused.reason,
        goat2_host::api::Reason::InvalidRequest.as_str()
    );
    // Review of bc1835a62c, finding 6: an id that is no registry agent id is refused before it
    // reaches the per-agent factory cache.
    for bad in [
        "Bad-Agent",
        "../x",
        " example-agent",
        "x/y",
        &"a".repeat(129),
    ] {
        let mut frame = add_agent("x");
        if let ClientFrame::SetProviderInstance { acp_agent_id, .. } = &mut frame {
            *acp_agent_id = Some(bad.into());
        }
        let refused = s.host.command(frame).await.unwrap_err();
        assert_eq!(
            refused.reason,
            goat2_host::api::Reason::InvalidRequest.as_str(),
            "{bad:?}"
        );
    }
}

/// v1 probe.ts:466-487 with the runtime coordinator: the probe's URL sign-in waits on the row as
/// `auth.action` until the person accepts, and the agent hears the consent.
#[tokio::test]
async fn accepting_a_probe_sign_in_reaches_the_agent() {
    let dir = tempfile::tempdir().unwrap();
    let answers = dir.path().join("answers.log");
    let s = setup(&[
        ("GOAT_ACP_URL_ELICITATION_ON_NEW", "1".into()),
        (
            "GOAT_ACP_URL_ELICITATION_ONCE_PATH",
            dir.path().join("once").display().to_string(),
        ),
        (
            "GOAT_ACP_ELICITATION_RESPONSE_LOG_PATH",
            answers.display().to_string(),
        ),
    ])
    .await;
    command(&s.host, prepare("example-agent")).await;
    command(&s.host, add_agent("example-agent")).await;
    let waiting = row(&s.host, "acp-example-agent", |e| {
        e.probe.auth.action.is_some() || settled(e)
    })
    .await;
    let action = waiting
        .probe
        .auth
        .action
        .expect("the sign-in waits on the row");
    assert_eq!(action.elicitation_id, "login-1");
    assert_eq!(action.url, "https://example.invalid/login");
    assert!(action.expires_at.is_some());
    // Another instance or an old id is refused without answering the agent.
    let wrong = command(&s.host, accept("acp-example-agent", "login-0")).await;
    assert_eq!(wrong.accepted, Some(false));
    let other = command(&s.host, accept("codex", "login-1")).await;
    assert_eq!(other.accepted, Some(false));
    let accepted = command(&s.host, accept("acp-example-agent", "login-1")).await;
    assert_eq!(accepted.accepted, Some(true));
    // The agent answers session/new once it has the consent; the probe's result is the row.
    let done = row(&s.host, "acp-example-agent", settled).await;
    assert!(done.probe.auth.action.is_none());
    let recorded = std::fs::read_to_string(&answers).unwrap();
    assert!(recorded.contains("accept"), "{recorded}");
    // Consent given once: a second accept finds nothing waiting.
    let again = command(&s.host, accept("acp-example-agent", "login-1")).await;
    assert_eq!(again.accepted, Some(false));
}

/// A session's URL sign-in is the thread's `signin` request; the row shows it and the same accept
/// command answers it. The link stays out of the thread log.
#[tokio::test]
async fn accepting_a_session_sign_in_reaches_the_agent() {
    let s = setup(&[("GOAT_ACP_EMIT_URL_ELICITATION", "1".into())]).await;
    command(&s.host, prepare("example-agent")).await;
    command(&s.host, add_agent("example-agent")).await;
    row(&s.host, "acp-example-agent", checked).await;
    let thread = start_thread(&s.host, "acp-example-agent", "sign me in").await;
    // Ends on whichever comes first: the sign-in on the row, or the run finishing without one.
    let waiting = tokio::select! {
        waiting = row(&s.host, "acp-example-agent", |e| e.probe.auth.action.is_some()) => waiting,
        finished = until(&s.host, &thread, |e| matches!(e, LogEvent::RunFinished(_))) => {
            panic!("the run finished before its sign-in reached the row: {finished:?}")
        }
    };
    let action = waiting
        .probe
        .auth
        .action
        .expect("the session's sign-in is on the row");
    assert_eq!(action.url, "https://example.invalid/sign-in");
    let accepted = command(&s.host, accept("acp-example-agent", &action.elicitation_id)).await;
    assert_eq!(accepted.accepted, Some(true));
    let finished = until(&s.host, &thread, |e| matches!(e, LogEvent::RunFinished(_))).await;
    assert!(matches!(finished, LogEvent::RunFinished(f) if f.outcome == RunOutcome::Completed));
    let log = assistant_text(&s.host, &thread);
    assert!(
        log.contains(r#"url elicitation: {\"action\":\"accept\"}"#),
        "{log}"
    );
    assert!(
        !log.contains("example.invalid"),
        "the sign-in link stays out of the log"
    );
}

// Provider sign-in for registry agents (v1 provider-acp-registry auth.ts + providerAuthFlow.ts).

const API_KEY: &str = "sk-goat2-registry-secret-4711";

/// An agent that needs a sign-in: an agent method (kept across processes in `state`), an env_var
/// method (`MOCK_API_KEY`) and a terminal one GOAT 2 cannot run. Logs inbound ACP frames,
/// its argv and whether it got the key.
fn sign_in_scenario(dir: &Path) -> Vec<(&'static str, String)> {
    vec![
        (
            "GOAT_ACP_AUTH_METHODS",
            json!([
                {"id": "agent-login", "name": "Sign in with Mock"},
                {"id": "api-key", "name": "Use Mock API key", "type": "env_var",
                 "vars": [{"name": "MOCK_API_KEY"}], "link": "https://example.invalid/keys"},
                {"id": "tty", "name": "Terminal login", "type": "terminal", "args": ["login"]}
            ])
            .to_string(),
        ),
        ("GOAT_ACP_AUTH_REQUIRED", "1".into()),
        ("GOAT_ACP_AUTH_ENV_VAR", "MOCK_API_KEY".into()),
        (
            "GOAT_ACP_AUTH_STATE_PATH",
            dir.join("signed-in").display().to_string(),
        ),
        (
            "GOAT_ACP_REQUEST_LOG_PATH",
            dir.join("requests.log").display().to_string(),
        ),
        (
            "GOAT_ACP_ARGV_LOG_PATH",
            dir.join("argv.log").display().to_string(),
        ),
        (
            "GOAT_ACP_ENV_LOG_PATH",
            dir.join("env.log").display().to_string(),
        ),
        ("GOAT_ACP_ENV_LOG_NAMES", "MOCK_API_KEY".into()),
    ]
}

fn auth_start(instance: &str, method: &str) -> ClientFrame {
    ClientFrame::ProviderAuthStart {
        machine: None,
        req_id: "r".into(),
        client_request_id: key(),
        instance_id: instance.into(),
        method_id: Some(method.into()),
    }
}

fn auth_cancel(instance: &str, flow_id: &str) -> ClientFrame {
    ClientFrame::ProviderAuthCancel {
        machine: None,
        req_id: "r".into(),
        client_request_id: key(),
        instance_id: instance.into(),
        flow_id: flow_id.into(),
    }
}

fn auth_respond(instance: &str, flow_id: &str, interaction_id: &str, value: &str) -> ClientFrame {
    ClientFrame::ProviderAuthRespond {
        machine: None,
        req_id: "r".into(),
        client_request_id: key(),
        instance_id: instance.into(),
        flow_id: flow_id.into(),
        interaction_id: interaction_id.into(),
        response: goat2_contracts::ProviderAuthResponse::Credentials {
            values: [("MOCK_API_KEY".to_owned(), value.to_owned())].into(),
        },
    }
}

fn phase(e: &ServerProviderEntry) -> Option<ProviderAuthPhase> {
    e.auth_flow.as_ref().map(|f| f.phase.clone())
}

fn ended(e: &ServerProviderEntry) -> bool {
    matches!(
        phase(e),
        Some(
            ProviderAuthPhase::Succeeded | ProviderAuthPhase::Failed | ProviderAuthPhase::Cancelled
        )
    )
}

/// The row after the re-probe that follows a sign-in: one checked after `before`.
async fn reprobed(host: &Host, instance: &str, before: &str) -> ServerProviderEntry {
    let before = before.to_owned();
    row(host, instance, move |e| {
        checked(e) && e.probe.checked_at != before
    })
    .await
}

/// A signed-out registry agent, prepared and listed: its first checked row.
async fn signed_out_agent(s: &Setup) -> ServerProviderEntry {
    command(&s.host, prepare("example-agent")).await;
    command(&s.host, add_agent("example-agent")).await;
    row(&s.host, "acp-example-agent", checked).await
}

/// Every providers list the host publishes, serialized, until the returned guard stops it.
fn record_lists(host: &Host) -> (Arc<std::sync::Mutex<String>>, tokio::task::JoinHandle<()>) {
    let seen = Arc::new(std::sync::Mutex::new(String::new()));
    let mut list = host.watch_providers();
    let into = seen.clone();
    let task = tokio::spawn(async move {
        loop {
            let frame = serde_json::to_string(&*list.borrow_and_update()).unwrap();
            into.lock().unwrap().push_str(&frame);
            if list.changed().await.is_err() {
                return;
            }
        }
    });
    (seen, task)
}

/// A writer for the test's tracing output (current-thread runtime: the host's tasks run here).
#[derive(Clone, Default)]
struct Logs(Arc<std::sync::Mutex<Vec<u8>>>);
impl std::io::Write for Logs {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Logs {
    type Writer = Logs;
    fn make_writer(&'a self) -> Logs {
        self.clone()
    }
}

/// (1) Once `initialize` advertised sign-in methods, the row can sign in and lists them idle
/// (v1 driverSnapshots.ts:69-79, auth.ts:166-176: env_var as credentials, and terminal on Unix
/// where the PTY runner is available).
#[tokio::test]
async fn a_signed_out_agent_offers_its_sign_in_methods() {
    let dir = tempfile::tempdir().unwrap();
    let s = setup(&sign_in_scenario(dir.path())).await;
    let entry = signed_out_agent(&s).await;
    assert_eq!(
        entry.probe.auth.status,
        goat2_contracts::ServerProviderAuthStatus::Unauthenticated
    );
    assert!(entry.setup.as_ref().unwrap().can_authenticate, "{entry:?}");
    let flow = entry.auth_flow.expect("an idle sign-in");
    assert_eq!(flow.phase, ProviderAuthPhase::Idle);
    assert_eq!(flow.flow_id, None);
    assert_eq!(flow.authorization_url, None);
    let methods: Vec<_> = flow
        .methods
        .unwrap()
        .into_iter()
        .map(|m| (m.id, m.name, m.r#type))
        .collect();
    let mut expected = vec![
        (
            "agent-login".to_owned(),
            "Sign in with Mock".to_owned(),
            goat2_contracts::ProviderAuthMethodType::Agent,
        ),
        (
            "api-key".to_owned(),
            "Use Mock API key".to_owned(),
            goat2_contracts::ProviderAuthMethodType::Credentials,
        ),
    ];
    if cfg!(unix) {
        expected.push((
            "tty".to_owned(),
            "Terminal login".to_owned(),
            goat2_contracts::ProviderAuthMethodType::Terminal,
        ));
    }
    assert_eq!(methods, expected);
}

/// (2) An agent method runs ACP `authenticate` on a fresh agent process, checks a session, and
/// the re-probe shows the instance signed in (v1 authenticationState.ts).
#[tokio::test]
async fn an_agent_method_signs_in_and_the_reprobe_is_authenticated() {
    let dir = tempfile::tempdir().unwrap();
    let s = setup(&sign_in_scenario(dir.path())).await;
    let before = signed_out_agent(&s).await;
    let started = command(&s.host, auth_start("acp-example-agent", "agent-login"))
        .await
        .auth_state
        .unwrap();
    assert_eq!(started.phase, ProviderAuthPhase::Starting);
    let first_flow = started.flow_id.clone().unwrap();
    let done = row(&s.host, "acp-example-agent", ended).await;
    let flow = done.auth_flow.as_ref().unwrap();
    assert_eq!(flow.phase, ProviderAuthPhase::Succeeded, "{flow:?}");
    assert_eq!(flow.message.as_deref(), Some("Sign-in complete."));
    assert_eq!(flow.flow_id.as_deref(), Some(first_flow.as_str()));
    let requests = std::fs::read_to_string(dir.path().join("requests.log")).unwrap();
    assert!(
        requests.contains(r#""method":"authenticate""#)
            && requests.contains(r#""methodId":"agent-login""#),
        "{requests}"
    );
    let after = reprobed(&s.host, "acp-example-agent", &before.probe.checked_at).await;
    assert_eq!(
        after.probe.auth.status,
        goat2_contracts::ServerProviderAuthStatus::Authenticated,
        "{:?}",
        after.probe
    );
    // Each start is a new flow.
    let again = command(&s.host, auth_start("acp-example-agent", "agent-login"))
        .await
        .auth_state
        .unwrap();
    assert_ne!(again.flow_id.as_deref(), Some(first_flow.as_str()));
}

/// (3) An env_var method asks for its key in a credentials interaction; the key reaches the agent
/// only through its environment, is kept as the instance's environment variable, and appears in
/// no providers frame, command reply, log line, ACP frame, argv or instances file.
#[tokio::test(flavor = "current_thread")]
async fn an_api_key_reaches_the_agent_only_through_its_environment() {
    let logs = Logs::default();
    goat2_host_testkit::keep_tracing_callsites_live();
    let _logging = tracing::subscriber::set_default(
        tracing_subscriber::fmt()
            .with_max_level(tracing::Level::TRACE)
            .with_writer(logs.clone())
            .with_ansi(false)
            .finish(),
    );
    // This test's tasks run on this thread, so the host's tracing goes to the capture.
    tracing::info!("capture check");
    let dir = tempfile::tempdir().unwrap();
    let s = setup(&sign_in_scenario(dir.path())).await;
    let before = signed_out_agent(&s).await;
    let (frames, recording) = record_lists(&s.host);
    let mut replies = String::new();
    let started = command(&s.host, auth_start("acp-example-agent", "api-key")).await;
    replies.push_str(&format!("{started:?}"));
    let flow_id = started.auth_state.unwrap().flow_id.unwrap();
    let waiting = row(&s.host, "acp-example-agent", |e| {
        phase(e) == Some(ProviderAuthPhase::Waiting) || ended(e)
    })
    .await;
    let state = waiting.auth_flow.unwrap();
    let Some(Some(goat2_contracts::ProviderAuthInteraction::Credentials { id, fields })) =
        state.interaction
    else {
        panic!("a credentials interaction: {state:?}");
    };
    assert_eq!(
        fields,
        [goat2_contracts::ProviderCredentialField {
            name: "MOCK_API_KEY".into(),
            label: "MOCK_API_KEY".into(),
            secret: true
        }]
    );
    // An answer for another interaction is refused and the flow keeps waiting.
    let wrong = s
        .host
        .command(auth_respond(
            "acp-example-agent",
            &flow_id,
            "other",
            API_KEY,
        ))
        .await
        .unwrap_err();
    replies.push_str(&format!("{wrong:?}"));
    let answered = command(
        &s.host,
        auth_respond("acp-example-agent", &flow_id, &id, API_KEY),
    )
    .await;
    replies.push_str(&format!("{answered:?}"));
    assert_eq!(
        answered.auth_state.unwrap().phase,
        ProviderAuthPhase::Verifying
    );
    let done = row(&s.host, "acp-example-agent", ended).await;
    assert_eq!(
        phase(&done),
        Some(ProviderAuthPhase::Succeeded),
        "{:?}",
        done.auth_flow
    );
    // Kept as the instance's environment variable: the name on the row, the value in the secrets file.
    assert_eq!(done.environment, ["MOCK_API_KEY"]);
    let after = reprobed(&s.host, "acp-example-agent", &before.probe.checked_at).await;
    assert_eq!(
        after.probe.auth.status,
        goat2_contracts::ServerProviderAuthStatus::Authenticated,
        "{:?}",
        after.probe
    );
    // The agent got it in its environment (the re-probe's process too: it is stored).
    let env = std::fs::read_to_string(dir.path().join("env.log")).unwrap();
    assert_eq!(env, json!({"MOCK_API_KEY": API_KEY}).to_string());
    let secrets = std::fs::read_to_string(s.data.join("provider-secrets.json")).unwrap();
    assert!(secrets.contains(API_KEY));
    recording.abort();
    let frames = frames.lock().unwrap().clone();
    assert!(
        frames.contains("MOCK_API_KEY"),
        "the recorder saw the lists"
    );
    let logs = String::from_utf8(logs.0.lock().unwrap().clone()).unwrap();
    assert!(logs.contains("capture check"), "the capture is on");
    for (what, text) in [
        ("providers frames", frames),
        ("command replies", replies),
        ("tracing", logs),
        (
            "argv",
            std::fs::read_to_string(dir.path().join("argv.log")).unwrap(),
        ),
        (
            "ACP frames",
            std::fs::read_to_string(dir.path().join("requests.log")).unwrap(),
        ),
        (
            "instances file",
            std::fs::read_to_string(s.data.join("provider-instances.json")).unwrap(),
        ),
    ] {
        assert!(!text.contains(API_KEY), "the key leaked into {what}");
    }
}

/// (4) Cancel ends the running flow (v1 providerAuthFlow.ts:467-487); its interaction is gone and
/// a stale flow cannot be cancelled or answered.
#[tokio::test]
async fn cancelling_a_sign_in_ends_its_flow() {
    let dir = tempfile::tempdir().unwrap();
    let s = setup(&sign_in_scenario(dir.path())).await;
    signed_out_agent(&s).await;
    let started = command(&s.host, auth_start("acp-example-agent", "api-key"))
        .await
        .auth_state
        .unwrap();
    let flow_id = started.flow_id.unwrap();
    let waiting = row(&s.host, "acp-example-agent", |e| {
        phase(e) == Some(ProviderAuthPhase::Waiting) || ended(e)
    })
    .await;
    assert_eq!(phase(&waiting), Some(ProviderAuthPhase::Waiting));
    let cancelled = command(&s.host, auth_cancel("acp-example-agent", &flow_id))
        .await
        .auth_state
        .unwrap();
    assert_eq!(cancelled.phase, ProviderAuthPhase::Cancelled);
    assert_eq!(cancelled.message.as_deref(), Some("Sign-in cancelled."));
    assert_eq!(cancelled.interaction, Some(None));
    let entry = row(&s.host, "acp-example-agent", ended).await;
    assert_eq!(phase(&entry), Some(ProviderAuthPhase::Cancelled));
    let again = s
        .host
        .command(auth_cancel("acp-example-agent", &flow_id))
        .await
        .unwrap_err();
    assert!(again.message.contains("no longer active"), "{again:?}");
    let answer = s
        .host
        .command(auth_respond("acp-example-agent", &flow_id, "x", API_KEY))
        .await
        .unwrap_err();
    assert!(!answer.message.contains(API_KEY));
    assert!(!dir.path().join("signed-in").exists());
}

fn logout(instance: &str) -> ClientFrame {
    ClientFrame::ProviderAuthLogout {
        req_id: "r".into(),
        client_request_id: key(),
        instance_id: instance.into(),
        machine: None,
    }
}

/// Sign in with the API key method; the row once the re-probe shows it signed in.
async fn signed_in_with_key(s: &Setup) -> ServerProviderEntry {
    signed_out_agent(s).await;
    let flow_id = command(&s.host, auth_start("acp-example-agent", "api-key"))
        .await
        .auth_state
        .unwrap()
        .flow_id
        .unwrap();
    let waiting = row(&s.host, "acp-example-agent", |e| {
        phase(e) == Some(ProviderAuthPhase::Waiting) || ended(e)
    })
    .await;
    let Some(Some(goat2_contracts::ProviderAuthInteraction::Credentials { id, .. })) =
        waiting.auth_flow.unwrap().interaction
    else {
        panic!("a credentials interaction");
    };
    command(
        &s.host,
        auth_respond("acp-example-agent", &flow_id, &id, API_KEY),
    )
    .await;
    let done = row(&s.host, "acp-example-agent", ended).await;
    assert_eq!(phase(&done), Some(ProviderAuthPhase::Succeeded));
    let after = row(&s.host, "acp-example-agent", |e| {
        e.probe.auth.status == goat2_contracts::ServerProviderAuthStatus::Authenticated
    })
    .await;
    assert!(
        std::fs::read_to_string(s.data.join("provider-secrets.json"))
            .unwrap()
            .contains(API_KEY)
    );
    after
}

/// Final review of c36434a8a6, finding 2: signing out removes the key a credentials sign-in
/// kept (secrets file, the instance's names, every later agent's environment) and the row is
/// no longer signed in, for an agent that advertises ACP `logout` (asked too) and one that does
/// not (v1 refused that sign-out and kept the key).
#[tokio::test]
async fn signing_out_removes_the_kept_key() {
    for advertises_logout in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let mut scenario = sign_in_scenario(dir.path());
        if advertises_logout {
            scenario.push(("GOAT_ACP_LOGOUT", "1".into()));
        }
        let s = setup(&scenario).await;
        let signed_in = signed_in_with_key(&s).await;
        assert_eq!(signed_in.environment, ["MOCK_API_KEY"]);
        let state = s
            .host
            .command(logout("acp-example-agent"))
            .await
            .unwrap_or_else(|e| panic!("logout (advertised: {advertises_logout}): {e:?}"))
            .auth_state
            .unwrap();
        assert_eq!(state.phase, ProviderAuthPhase::Idle);
        assert_eq!(state.message.as_deref(), Some("Signed out."));
        // The re-probe that follows the sign-out.
        let after = reprobed(&s.host, "acp-example-agent", &signed_in.probe.checked_at).await;
        assert!(
            after.environment.is_empty(),
            "advertised: {advertises_logout}: {:?}",
            after.environment
        );
        assert_eq!(
            after.probe.auth.status,
            goat2_contracts::ServerProviderAuthStatus::Unauthenticated,
            "advertised: {advertises_logout}: {:?}",
            after.probe
        );
        let secrets = std::fs::read_to_string(s.data.join("provider-secrets.json")).unwrap();
        assert!(
            !secrets.contains(API_KEY),
            "advertised: {advertises_logout}"
        );
        let instances = std::fs::read_to_string(s.data.join("provider-instances.json")).unwrap();
        assert!(!instances.contains("MOCK_API_KEY"), "{instances}");
        // The re-probe's agent started without it.
        assert_eq!(
            std::fs::read_to_string(dir.path().join("env.log")).unwrap(),
            json!({"MOCK_API_KEY": null}).to_string()
        );
        let requests = std::fs::read_to_string(dir.path().join("requests.log")).unwrap();
        assert_eq!(
            requests.contains(r#""method":"logout""#),
            advertises_logout,
            "{requests}"
        );
    }
}

// P2-B sign-in fix round (P2-M's check with Qwen Code 0.29.0 and Cline 3.0.76).

/// Qwen Code's base URL for [an_agents_failure_detail_reaches_the_failed_sign_in]: an instance
/// variable the agent echoes in its error.
const BASE_URL_SECRET: &str = "https://proxy.invalid/t-goat2-base-url-secret-9031";

/// A signed-out agent like Qwen Code 0.29.0: `authenticate` fails unless `OPENAI_API_KEY` is
/// in its environment. Listed with these instance variables.
async fn qwen_like_agent(dir: &Path, environment: &[(&str, &str)]) -> Setup {
    let mut scenario = sign_in_scenario(dir);
    scenario.push(("GOAT_ACP_AUTH_NEEDS_ENV", "OPENAI_API_KEY".into()));
    let s = setup(&scenario).await;
    command(&s.host, prepare("example-agent")).await;
    command(&s.host, add_agent_with_env("example-agent", environment)).await;
    row(&s.host, "acp-example-agent", checked).await;
    s
}

/// Fix A: an agent that fails `authenticate` with "Internal error" and its reason in
/// `data.details` shows that reason in the failed flow; an instance variable it echoes is
/// replaced.
#[tokio::test]
async fn an_agents_failure_detail_reaches_the_failed_sign_in() {
    let dir = tempfile::tempdir().unwrap();
    let s = qwen_like_agent(dir.path(), &[("OPENAI_BASE_URL", BASE_URL_SECRET)]).await;
    command(&s.host, auth_start("acp-example-agent", "agent-login")).await;
    let done = row(&s.host, "acp-example-agent", ended).await;
    let flow = done.auth_flow.unwrap();
    assert_eq!(flow.phase, ProviderAuthPhase::Failed, "{flow:?}");
    assert_eq!(
        flow.message.as_deref(),
        Some(
            "The ACP agent could not complete sign-in. Internal error: Missing API key for \
             openai auth. Current model: 'coder-model', baseUrl: '<redacted>'. Provide an API \
             key via settings (security.auth.apiKey), or set the environment variable \
             'OPENAI_API_KEY'."
        )
    );
}

/// Fix A: an instance environment variable (set in the provider's settings, kept in the secrets
/// file) reaches the agent process that runs `authenticate`: the mock signs in only with it.
#[tokio::test]
async fn an_instance_variable_reaches_the_agent_that_signs_in() {
    let dir = tempfile::tempdir().unwrap();
    let s = qwen_like_agent(dir.path(), &[("OPENAI_API_KEY", API_KEY)]).await;
    command(&s.host, auth_start("acp-example-agent", "agent-login")).await;
    let done = row(&s.host, "acp-example-agent", ended).await;
    let flow = done.auth_flow.unwrap();
    assert_eq!(flow.phase, ProviderAuthPhase::Succeeded, "{flow:?}");
    let requests = std::fs::read_to_string(dir.path().join("requests.log")).unwrap();
    assert!(
        requests.contains(r#""methodId":"agent-login""#),
        "{requests}"
    );
}

// Fix round 2 (review of 0ea8c40403): redaction on every sign-in path, before the cut.

/// A signed-out agent listed with `OPENAI_BASE_URL` as an instance variable, whose
/// `failing` request answers "Internal error" echoing that value in `data.details`.
async fn echoing_agent(dir: &Path, failing: &str, base_url: &str) -> Setup {
    let mut scenario = sign_in_scenario(dir);
    scenario.push(("GOAT_ACP_FAIL_ECHOING", failing.into()));
    scenario.push(("GOAT_ACP_LOGOUT", "1".into()));
    let s = setup(&scenario).await;
    command(&s.host, prepare("example-agent")).await;
    command(
        &s.host,
        add_agent_with_env("example-agent", &[("OPENAI_BASE_URL", base_url)]),
    )
    .await;
    row(&s.host, "acp-example-agent", checked).await;
    s
}

/// Finding 1: sign-in method discovery (an `initialize` that fails) replaces an instance value
/// the agent echoes.
#[tokio::test]
async fn a_failed_discovery_replaces_an_echoed_instance_value() {
    let dir = tempfile::tempdir().unwrap();
    let s = echoing_agent(dir.path(), "initialize", BASE_URL_SECRET).await;
    command(&s.host, auth_start("acp-example-agent", "agent-login")).await;
    let done = row(&s.host, "acp-example-agent", ended).await;
    let flow = done.auth_flow.unwrap();
    assert_eq!(flow.phase, ProviderAuthPhase::Failed, "{flow:?}");
    assert_eq!(
        flow.message.as_deref(),
        Some(
            "Could not discover this agent's sign-in methods. Internal error: bad baseUrl <redacted>"
        )
    );
}

/// Finding 1: a failed ACP `logout` replaces an instance value the agent echoes in the
/// command's error.
#[tokio::test]
async fn a_failed_logout_replaces_an_echoed_instance_value() {
    let dir = tempfile::tempdir().unwrap();
    let s = echoing_agent(dir.path(), "logout", BASE_URL_SECRET).await;
    let error = s
        .host
        .command(logout("acp-example-agent"))
        .await
        .unwrap_err();
    assert!(
        error.message.ends_with(
            "This ACP agent could not sign out. It may not advertise logout support. \
             Internal error: bad baseUrl <redacted>"
        ),
        "{error:?}"
    );
    assert!(!format!("{error:?}").contains("secret-9031"));
}

// Fix round 3 (review of aa3df35f38).

/// Finding 1 (the reviewer's probe): an instance secret the agent prints in a URL on stderr
/// while it signs in is never the published sign-in link, from a line that is no sign-in prompt
/// or one with user info; the next usable prompt link is used.
#[tokio::test]
async fn an_instance_secret_in_a_stderr_url_is_never_the_sign_in_link() {
    let secret_url = "https://u:sk-live-review-123456@proxy.invalid/v1";
    let link = "https://authkit.example.invalid/device?user_code=AB12-CD34";
    let dir = tempfile::tempdir().unwrap();
    let (s, fifo) = device_login_agent_with_env(
        dir.path(),
        &[
            &format!("[agent] using base url {secret_url}"),
            "[acp/auth] Sign in at https://u:sk-live-review-123456@proxy.invalid/login",
            "[acp/auth] Log in at https://proxy.invalid/login?key=sk-live-review-123456",
            &format!("[acp/auth] {link}"),
        ],
        &[("OPENAI_BASE_URL", secret_url)],
    )
    .await;
    let (frames, recording) = record_lists(&s.host);
    command(&s.host, auth_start("acp-example-agent", "agent-login")).await;
    let waiting = waiting_or_ended(&s).await;
    assert_eq!(waiting.phase, ProviderAuthPhase::Waiting, "{waiting:?}");
    assert_eq!(waiting.authorization_url.as_deref(), Some(link));
    finish_in_browser(fifo).await;
    let done = row(&s.host, "acp-example-agent", ended).await;
    assert_eq!(phase(&done), Some(ProviderAuthPhase::Succeeded));
    recording.abort();
    assert!(!frames.lock().unwrap().contains("sk-live-review"));
}

/// Finding 2: a value the person typed into a secret credentials field is replaced in the
/// failed flow whatever its length.
#[tokio::test]
async fn a_short_value_the_person_gave_is_replaced() {
    let dir = tempfile::tempdir().unwrap();
    let mut scenario = sign_in_scenario(dir.path());
    scenario.push(("GOAT_ACP_FAIL_ECHOING", "session/new".into()));
    scenario.push(("GOAT_ACP_FAIL_ECHO_VAR", "MOCK_API_KEY".into()));
    let s = setup(&scenario).await;
    signed_out_agent(&s).await;
    let flow_id = command(&s.host, auth_start("acp-example-agent", "api-key"))
        .await
        .auth_state
        .unwrap()
        .flow_id
        .unwrap();
    let Some(Some(goat2_contracts::ProviderAuthInteraction::Credentials { id, .. })) =
        waiting_or_ended(&s).await.interaction
    else {
        panic!("a credentials interaction");
    };
    command(
        &s.host,
        auth_respond("acp-example-agent", &flow_id, &id, "pin42"),
    )
    .await;
    let done = row(&s.host, "acp-example-agent", ended).await;
    assert_eq!(
        done.auth_flow.unwrap().message.as_deref(),
        Some(
            "The provider could not create a session after sign-in. Internal error: bad baseUrl \
             <redacted>"
        )
    );
}

/// Finding 4: a percent-encoded echo of an instance value is replaced.
#[tokio::test]
async fn a_percent_encoded_echo_is_replaced() {
    let dir = tempfile::tempdir().unwrap();
    let mut scenario = sign_in_scenario(dir.path());
    scenario.push(("GOAT_ACP_FAIL_ECHOING", "initialize".into()));
    scenario.push(("GOAT_ACP_FAIL_ECHO_ENCODED", "1".into()));
    let s = setup(&scenario).await;
    command(&s.host, prepare("example-agent")).await;
    command(
        &s.host,
        add_agent_with_env("example-agent", &[("OPENAI_BASE_URL", BASE_URL_SECRET)]),
    )
    .await;
    row(&s.host, "acp-example-agent", checked).await;
    command(&s.host, auth_start("acp-example-agent", "agent-login")).await;
    let done = row(&s.host, "acp-example-agent", ended).await;
    assert_eq!(
        done.auth_flow.unwrap().message.as_deref(),
        Some(
            "Could not discover this agent's sign-in methods. Internal error: bad baseUrl <redacted>"
        )
    );
}

/// Finding 3: a value the agent inherits whose name looks secret is replaced when the agent
/// echoes it (here in a failed discovery).
#[tokio::test]
async fn an_inherited_secret_the_agent_echoes_is_replaced() {
    let dir = tempfile::tempdir().unwrap();
    let mut scenario = sign_in_scenario(dir.path());
    scenario.push(("GOAT_ACP_FAIL_ECHOING", "initialize".into()));
    scenario.push(("GOAT_ACP_FAIL_ECHO_VAR", "PROXY_AUTH_TOKEN".into()));
    let s = setup_with_host_env(
        &scenario,
        None,
        &[("PROXY_AUTH_TOKEN", "tok-inherited-7781-secret")],
    )
    .await;
    signed_out_agent(&s).await;
    command(&s.host, auth_start("acp-example-agent", "agent-login")).await;
    let done = row(&s.host, "acp-example-agent", ended).await;
    assert_eq!(
        done.auth_flow.unwrap().message.as_deref(),
        Some(
            "Could not discover this agent's sign-in methods. Internal error: bad baseUrl <redacted>"
        )
    );
}

/// Finding 2: a value that crosses v1's 500-character cut leaves no part of itself.
#[tokio::test]
async fn a_long_echoed_value_is_replaced_before_the_cut() {
    let long = format!("https://u:sk-live-{}@proxy.invalid/x", "A".repeat(600));
    let dir = tempfile::tempdir().unwrap();
    let s = qwen_like_agent(dir.path(), &[("OPENAI_BASE_URL", &long)]).await;
    command(&s.host, auth_start("acp-example-agent", "agent-login")).await;
    let done = row(&s.host, "acp-example-agent", ended).await;
    let message = done.auth_flow.unwrap().message.unwrap();
    assert!(
        message.contains("baseUrl: '<redacted>'") && !message.contains("sk-live"),
        "{message}"
    );
}

/// Finding 3: a short instance value is not plausibly secret; ordinary words stay readable.
#[tokio::test]
async fn a_short_instance_value_is_left_in_the_message() {
    let dir = tempfile::tempdir().unwrap();
    let s = qwen_like_agent(dir.path(), &[("OPENAI_BASE_URL", "openai")]).await;
    command(&s.host, auth_start("acp-example-agent", "agent-login")).await;
    let done = row(&s.host, "acp-example-agent", ended).await;
    let message = done.auth_flow.unwrap().message.unwrap();
    assert!(
        message.contains("Missing API key for openai auth.")
            && message.contains("baseUrl: 'openai'")
            && !message.contains("<redacted>"),
        "{message}"
    );
}

/// An agent whose `authenticate` prints `lines` on stderr, then waits until the returned pipe
/// is written (the person finished in the browser).
async fn device_login_agent(dir: &Path, lines: &[&str]) -> (Setup, PathBuf) {
    device_login_agent_with_env(dir, lines, &[]).await
}

/// [device_login_agent] listed with these instance variables.
async fn device_login_agent_with_env(
    dir: &Path,
    lines: &[&str],
    environment: &[(&str, &str)],
) -> (Setup, PathBuf) {
    let fifo = dir.join("signed-in-browser");
    assert!(
        std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap()
            .success()
    );
    let mut scenario = sign_in_scenario(dir);
    scenario.push(("GOAT_ACP_AUTH_STDERR", lines.join("\n")));
    scenario.push(("GOAT_ACP_AUTH_HOLD_FIFO", fifo.display().to_string()));
    let s = setup(&scenario).await;
    command(&s.host, prepare("example-agent")).await;
    command(&s.host, add_agent_with_env("example-agent", environment)).await;
    row(&s.host, "acp-example-agent", checked).await;
    (s, fifo)
}

/// The person finished in the browser: the agent answers `authenticate`.
async fn finish_in_browser(fifo: PathBuf) {
    tokio::task::spawn_blocking(move || std::fs::write(fifo, "done"))
        .await
        .unwrap()
        .unwrap();
}

/// The flow's first `waiting` row (or its end).
async fn waiting_or_ended(s: &Setup) -> goat2_contracts::ProviderAuthState {
    row(&s.host, "acp-example-agent", |e| {
        phase(e) == Some(ProviderAuthPhase::Waiting) || ended(e)
    })
    .await
    .auth_flow
    .unwrap()
}

/// Fix B: Cline 3.0.76's device-code login sends no elicitation; it prints the code and the link
/// on stderr and waits. The flow waits with the link as `authorizationUrl` and the code in its
/// message, then completes when `authenticate` does. The link stays out of tracing.
#[tokio::test(flavor = "current_thread")]
async fn a_sign_in_link_on_stderr_becomes_the_authorization_url() {
    let logs = Logs::default();
    goat2_host_testkit::keep_tracing_callsites_live();
    let _logging = tracing::subscriber::set_default(
        tracing_subscriber::fmt()
            .with_max_level(tracing::Level::TRACE)
            .with_writer(logs.clone())
            .with_ansi(false)
            .finish(),
    );
    tracing::info!("capture check");
    let link = "https://authkit.example.invalid/device?user_code=HFDJ-KZGB";
    let dir = tempfile::tempdir().unwrap();
    let (s, fifo) = device_login_agent(
        dir.path(),
        &[
            "[acp/auth] Starting OAuth login for cline…",
            "[acp/auth] Enter this code in your browser: HFDJ-KZGB",
            &format!("[acp/auth] {link}"),
        ],
    )
    .await;
    let (frames, recording) = record_lists(&s.host);
    command(&s.host, auth_start("acp-example-agent", "agent-login")).await;
    let waiting = waiting_or_ended(&s).await;
    assert_eq!(waiting.phase, ProviderAuthPhase::Waiting, "{waiting:?}");
    assert_eq!(waiting.authorization_url.as_deref(), Some(link));
    assert_eq!(
        waiting.message.as_deref(),
        Some("Enter code HFDJ-KZGB on the sign-in page.")
    );
    assert_eq!(waiting.interaction, Some(None));
    finish_in_browser(fifo).await;
    let done = row(&s.host, "acp-example-agent", ended).await;
    let flow = done.auth_flow.unwrap();
    assert_eq!(flow.phase, ProviderAuthPhase::Succeeded, "{flow:?}");
    assert_eq!(flow.authorization_url, None);
    recording.abort();
    assert!(frames.lock().unwrap().contains(link));
    let logs = String::from_utf8(logs.0.lock().unwrap().clone()).unwrap();
    assert!(logs.contains("capture check"), "the capture is on");
    assert!(
        !logs.contains("authkit.example.invalid"),
        "the link leaked into tracing"
    );
}

/// Fix B: plain http and malformed links on stderr are ignored; the first usable https link is
/// the flow's, a later one never replaces it.
#[tokio::test]
async fn only_the_first_usable_https_link_on_stderr_is_used() {
    let dir = tempfile::tempdir().unwrap();
    let (s, fifo) = device_login_agent(
        dir.path(),
        &[
            "Open http://insecure.example.invalid/device",
            "Open https:// now",
            "Open https://[::1/login",
            "Then sign in at https://example.invalid/device",
            "Or sign in at https://example.invalid/second",
        ],
    )
    .await;
    let (frames, recording) = record_lists(&s.host);
    command(&s.host, auth_start("acp-example-agent", "agent-login")).await;
    let waiting = waiting_or_ended(&s).await;
    assert_eq!(waiting.phase, ProviderAuthPhase::Waiting, "{waiting:?}");
    assert_eq!(
        waiting.authorization_url.as_deref(),
        Some("https://example.invalid/device")
    );
    assert_eq!(
        waiting.message.as_deref(),
        Some("Complete sign-in to continue.")
    );
    finish_in_browser(fifo).await;
    let done = row(&s.host, "acp-example-agent", ended).await;
    assert_eq!(phase(&done), Some(ProviderAuthPhase::Succeeded));
    recording.abort();
    let frames = frames.lock().unwrap().clone();
    for ignored in ["insecure.example.invalid", "[::1", "example.invalid/second"] {
        assert!(!frames.contains(ignored), "{ignored} was used");
    }
}

/// Final review of c36434a8a6, finding 3: a sign-in that stopped a probe waiting for URL consent
/// and then ended (here cancelled) checks the instance again, so its row leaves "Checking ACP
/// Registry agent readiness...".
#[tokio::test]
async fn an_ended_sign_in_checks_the_instance_it_stopped_a_probe_of() {
    let dir = tempfile::tempdir().unwrap();
    let mut scenario = sign_in_scenario(dir.path());
    scenario.retain(|(name, _)| *name != "GOAT_ACP_AUTH_REQUIRED");
    scenario.push(("GOAT_ACP_URL_ELICITATION_ON_NEW", "1".into()));
    scenario.push((
        "GOAT_ACP_URL_ELICITATION_ONCE_PATH",
        dir.path().join("once").display().to_string(),
    ));
    let s = setup(&scenario).await;
    command(&s.host, prepare("example-agent")).await;
    command(&s.host, add_agent("example-agent")).await;
    let waiting = row(&s.host, "acp-example-agent", |e| {
        e.probe.auth.action.is_some() || settled(e)
    })
    .await;
    assert_eq!(
        waiting.probe.message.as_deref(),
        Some("Checking ACP Registry agent readiness...")
    );
    let flow_id = command(&s.host, auth_start("acp-example-agent", "api-key"))
        .await
        .auth_state
        .unwrap()
        .flow_id
        .unwrap();
    row(&s.host, "acp-example-agent", |e| {
        phase(e) == Some(ProviderAuthPhase::Waiting) || ended(e)
    })
    .await;
    command(&s.host, auth_cancel("acp-example-agent", &flow_id)).await;
    let done = row(&s.host, "acp-example-agent", |e| settled(e) && ended(e)).await;
    assert_eq!(phase(&done), Some(ProviderAuthPhase::Cancelled));
}

/// Final review of c36434a8a6, finding 4: an agent's credential names are asked for once each,
/// and a method naming one GOAT 2 cannot set ends with a reason instead of a step nobody can
/// answer.
#[tokio::test]
async fn credential_steps_ask_only_for_settable_names() {
    let dir = tempfile::tempdir().unwrap();
    let mut scenario = sign_in_scenario(dir.path());
    assert_eq!(scenario[0].0, "GOAT_ACP_AUTH_METHODS");
    scenario[0].1 = json!([
        {"id": "api-key", "name": "Use Mock API key", "type": "env_var",
         "vars": [{"name": "MOCK_API_KEY"}, {"name": "MOCK_API_KEY"}]},
        {"id": "path", "name": "Set the search path", "type": "env_var", "vars": [{"name": "PATH"}]},
        {"id": "token", "name": "Host token", "type": "env_var",
         "vars": [{"name": "MOCK_API_KEY"}, {"name": "GOAT2_HOST_TOKEN"}]}
    ])
    .to_string();
    let s = setup(&scenario).await;
    signed_out_agent(&s).await;
    let flow_id = command(&s.host, auth_start("acp-example-agent", "api-key"))
        .await
        .auth_state
        .unwrap()
        .flow_id
        .unwrap();
    let waiting = row(&s.host, "acp-example-agent", |e| {
        phase(e) == Some(ProviderAuthPhase::Waiting) || ended(e)
    })
    .await;
    let Some(Some(goat2_contracts::ProviderAuthInteraction::Credentials { id, fields })) =
        waiting.auth_flow.clone().unwrap().interaction
    else {
        panic!("a credentials interaction: {:?}", waiting.auth_flow);
    };
    let names: Vec<_> = fields.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(names, ["MOCK_API_KEY"]);
    command(
        &s.host,
        auth_respond("acp-example-agent", &flow_id, &id, API_KEY),
    )
    .await;
    let done = row(&s.host, "acp-example-agent", ended).await;
    assert_eq!(
        phase(&done),
        Some(ProviderAuthPhase::Succeeded),
        "{:?}",
        done.auth_flow
    );
    for method in ["path", "token"] {
        let (frames, recording) = record_lists(&s.host);
        let flow = command(&s.host, auth_start("acp-example-agent", method))
            .await
            .auth_state
            .unwrap()
            .flow_id;
        let done = row(&s.host, "acp-example-agent", |e| {
            (ended(e) || phase(e) == Some(ProviderAuthPhase::Waiting))
                && e.auth_flow.as_ref().unwrap().flow_id == flow
        })
        .await;
        recording.abort();
        let state = done.auth_flow.unwrap();
        assert_eq!(
            state.phase,
            ProviderAuthPhase::Failed,
            "{method}: {state:?}"
        );
        assert_eq!(
            state.message.as_deref(),
            Some("This sign-in method asks for an environment variable GOAT 2 cannot set.")
        );
        let frames = frames.lock().unwrap().clone();
        assert!(!frames.contains(r#""PATH""#), "{method}: no step was shown");
        assert!(
            !frames.contains("GOAT2_HOST_TOKEN"),
            "{method}: no step was shown"
        );
    }
}

/// Final review of c36434a8a6, finding 6 (v1 auth.ts:238-239).
#[tokio::test]
async fn a_disabled_registry_instance_cannot_sign_in() {
    let dir = tempfile::tempdir().unwrap();
    let s = setup(&sign_in_scenario(dir.path())).await;
    signed_out_agent(&s).await;
    let mut off = add_agent("example-agent");
    if let ClientFrame::SetProviderInstance { enabled, .. } = &mut off {
        *enabled = false;
    }
    command(&s.host, off).await;
    let refused = s
        .host
        .command(auth_start("acp-example-agent", "agent-login"))
        .await
        .unwrap_err();
    assert_eq!(refused.message, "Enable this provider before signing in.");
    let requests = std::fs::read_to_string(dir.path().join("requests.log")).unwrap_or_default();
    assert!(
        !requests.contains(r#""method":"authenticate""#),
        "{requests}"
    );
}

/// Final review of c36434a8a6, finding 7: setup flags are per instance (v1 builds one driver
/// per instance): a second, never probed instance of the agent does not show the first one's.
#[tokio::test]
async fn setup_flags_belong_to_their_instance() {
    let dir = tempfile::tempdir().unwrap();
    let s = setup(&sign_in_scenario(dir.path())).await;
    let first = signed_out_agent(&s).await;
    assert!(first.setup.as_ref().unwrap().can_authenticate);
    let mut second = add_agent("example-agent");
    if let ClientFrame::SetProviderInstance {
        instance_id,
        enabled,
        ..
    } = &mut second
    {
        *instance_id = "acp-example-agent-off".into();
        *enabled = false;
    }
    command(&s.host, second).await;
    let off = row(&s.host, "acp-example-agent-off", |_| true).await;
    assert!(
        !off.setup.as_ref().unwrap().can_authenticate,
        "{:?}",
        off.setup
    );
    let first = row(&s.host, "acp-example-agent", |_| true).await;
    assert!(first.setup.as_ref().unwrap().can_authenticate);
}

/// The instance's row on the list published last.
fn current_row(host: &Host, instance: &str) -> ServerProviderEntry {
    host.watch_providers()
        .borrow()
        .as_ref()
        .and_then(|list| {
            list.iter()
                .find(|e| e.instance_id.as_str() == instance)
                .cloned()
        })
        .unwrap_or_else(|| panic!("{instance} is listed"))
}

/// Final review 3 of 0d04039bd6, L1 (v1 driverSnapshots.ts:71-78): turning a registry instance
/// off drops the sign-in it offered: setup no longer says it can authenticate and its idle sign-in
/// methods are gone.
#[tokio::test]
async fn a_turned_off_registry_instance_offers_no_sign_in() {
    let dir = tempfile::tempdir().unwrap();
    let s = setup(&sign_in_scenario(dir.path())).await;
    let on = signed_out_agent(&s).await;
    assert!(on.setup.as_ref().unwrap().can_authenticate);
    assert_eq!(phase(&on), Some(ProviderAuthPhase::Idle));
    let mut off = add_agent("example-agent");
    if let ClientFrame::SetProviderInstance { enabled, .. } = &mut off {
        *enabled = false;
    }
    command(&s.host, off).await;
    let entry = current_row(&s.host, "acp-example-agent");
    assert!(!entry.enabled);
    assert!(
        !entry.setup.as_ref().unwrap().can_authenticate,
        "{:?}",
        entry.setup
    );
    assert_eq!(entry.auth_flow, None);
}

/// Final review 3 of 0d04039bd6, L2: signing out ends a probe that waits for URL consent (it runs
/// on the agent started before the sign-out), so the next check is a fresh one and the old
/// "Checking…" row and its sign-in link do not come back.
#[tokio::test]
async fn signing_out_ends_a_probe_waiting_for_consent() {
    let dir = tempfile::tempdir().unwrap();
    let mut scenario = sign_in_scenario(dir.path());
    scenario.retain(|(name, _)| *name != "GOAT_ACP_AUTH_REQUIRED");
    scenario.push(("GOAT_ACP_URL_ELICITATION_ON_NEW", "1".into()));
    scenario.push((
        "GOAT_ACP_URL_ELICITATION_ONCE_PATH",
        dir.path().join("once").display().to_string(),
    ));
    let s = setup(&scenario).await;
    command(&s.host, prepare("example-agent")).await;
    command(&s.host, add_agent("example-agent")).await;
    let waiting = row(&s.host, "acp-example-agent", |e| {
        e.probe.auth.action.is_some() || settled(e)
    })
    .await;
    assert!(waiting.probe.auth.action.is_some(), "{:?}", waiting.probe);
    command(&s.host, logout("acp-example-agent")).await;
    // The re-probe after the sign-out lands a checked row (the bound only stops a hang).
    let entry = tokio::time::timeout(
        std::time::Duration::from_secs(20),
        row(&s.host, "acp-example-agent", settled),
    )
    .await
    .expect("a checked row after the sign-out, not the old probe's \"Checking\" row");
    assert!(entry.probe.auth.action.is_none(), "{:?}", entry.probe);
}

/// Review of bc1835a62c, finding 2: after a restart a signed-out agent's URL sign-in is on the
/// first list (v1 driverSnapshots.ts:108-120), which is not held for the probe; the action expires
/// when the probe that holds it ends (v1 probe.ts:72, 60 s), and accepting it still reaches the
/// agent.
#[tokio::test]
async fn the_first_list_shows_a_probe_sign_in_at_once() {
    let dir = tempfile::tempdir().unwrap();
    let answers = dir.path().join("answers.log");
    let s = setup_with(
        &[
            ("GOAT_ACP_URL_ELICITATION_ON_NEW", "1".into()),
            (
                "GOAT_ACP_ELICITATION_RESPONSE_LOG_PATH",
                answers.display().to_string(),
            ),
        ],
        Some("example-agent"),
    )
    .await;
    let entry = s
        .first_list
        .iter()
        .find(|e| e.instance_id.as_str() == "acp-example-agent")
        .expect("the agent is listed");
    let action = entry
        .probe
        .auth
        .action
        .clone()
        .unwrap_or_else(|| panic!("the sign-in is on the first list: {:?}", entry.probe));
    assert_eq!(action.url, "https://example.invalid/login");
    assert!(entry.probe.installed);
    let open = chrono_like(action.expires_at.as_deref().unwrap())
        - chrono_like(action.created_at.as_deref().unwrap());
    assert!(
        open > 0 && open <= 60_000,
        "consent stays open as long as the probe: {open} ms"
    );
    let accepted = command(&s.host, accept("acp-example-agent", &action.elicitation_id)).await;
    assert_eq!(accepted.accepted, Some(true));
    // The probe that held it ends with the agent's answer, and that is the row (no new probe).
    let done = row(&s.host, "acp-example-agent", settled).await;
    assert!(done.probe.auth.action.is_none(), "{:?}", done.probe);
    assert!(
        std::fs::read_to_string(&answers)
            .unwrap()
            .contains("accept")
    );
}

/// Milliseconds since the epoch of an RFC 3339 time.
fn chrono_like(t: &str) -> i64 {
    chrono::DateTime::parse_from_rfc3339(t)
        .unwrap_or_else(|e| panic!("{t:?} is not RFC 3339: {e}"))
        .timestamp_millis()
}

#[test]
fn chrono_like_spans_month_ends() {
    assert_eq!(
        chrono_like("2026-12-01T00:00:00.010Z") - chrono_like("2026-11-30T23:59:59.990Z"),
        20
    );
}

/// Review of bc1835a62c, finding 4: search and prepare run outside the command lock, yet a second
/// frame with the same clientRequestId while the first runs gets the first one's reply and never
/// runs again (one npm install).
#[tokio::test]
async fn a_repeated_prepare_runs_once() {
    let s = setup(&[]).await;
    let frame = prepare("example-agent");
    let (first, second) =
        tokio::join!(s.host.command(frame.clone()), s.host.command(frame.clone()));
    let (first, second) = (first.unwrap(), second.unwrap());
    assert_eq!(first.registry_prepare, second.registry_prepare);
    assert_eq!(
        [first.deduped, second.deduped]
            .iter()
            .filter(|d| **d == Some(true))
            .count(),
        1,
        "exactly one reply is the deduped one"
    );
    let npm = std::fs::read_to_string(&s.npm_log).unwrap();
    assert_eq!(npm.matches("install --global").count(), 1, "{npm}");
    // Another key with other arguments while nothing runs is refused as a conflict.
    let mut other = prepare("second-agent");
    if let ClientFrame::PrepareAcpRegistryAgent {
        client_request_id, ..
    } = &mut other
    {
        *client_request_id = frame.client_request_id().unwrap().to_owned();
    }
    let conflict = s.host.command(other).await.unwrap_err();
    assert_eq!(
        conflict.reason,
        goat2_host::api::Reason::IdempotencyConflict.as_str()
    );
}

/// Review of bc1835a62c, finding 6: a launch a newer prepare replaced is dropped (with its temp
/// folder lease, v1 registryRuntimeTemp.ts) once nothing runs on it: at once when idle, else when
/// its last session ends. Antigravity's registry agent is the one with a lease.
#[tokio::test]
async fn a_replaced_launch_goes_when_its_last_session_ends() {
    use goat2_engine_api::{EngineFactory, ProviderTarget};
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let data = root.join("data");
    std::fs::create_dir_all(&data).unwrap();
    let agent = root.join("agent.sh");
    executable(&agent, &format!("#!/bin/sh\nexec '{MOCK_AGENT}' \"$@\"\n"));
    let installs = NPM_FIXTURE.replace(
        r#"printf '#!/bin/sh\n' > "$executable""#,
        r#"cp "$FAKE_NPM_AGENT" "$executable""#,
    );
    let toolchain = root.join("fake-node/bin");
    executable(&toolchain.join("npm"), &installs);
    let path = |p: &Path| p.display().to_string();
    let environment = [
        ("PATH", format!("{}:/usr/bin:/bin", path(&toolchain))),
        ("FAKE_NPM_LOG", path(&root.join("npm.log"))),
        ("FAKE_NPM_PREFIX", path(&root.join("external-npm-global"))),
        ("FAKE_NPM_AGENT", path(&agent)),
        (
            "FAKE_NPM_MANIFEST",
            json!({"name": "@example/acp", "version": "1.2.3", "bin": {"example-agent": "dist/cli.js"}})
                .to_string(),
        ),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_owned(), v))
    .collect();
    let registry = RegistrySource::with_transports(
        &data,
        CatalogOptions {
            registry_url: Some(REGISTRY_URL.into()),
            ..CatalogOptions::under(&data)
        },
        Arc::new(Index(
            json!({"version": "1.0.0", "agents": [npx_agent("antigravity-acp", "Antigravity")]})
                .to_string(),
        )),
        Arc::new(NoDownloads),
        HostContext {
            environment,
            ..HostContext::current()
        },
    );
    let leases = || {
        std::fs::read_dir(data.join("userdata/antigravity-tmp/acp-registry"))
            .map(|d| d.count())
            .unwrap_or(0)
    };
    let target = ProviderTarget {
        instance_id: "acp-antigravity-acp".into(),
        launch: None,
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    };
    registry.prepare("antigravity-acp".into()).await.unwrap();
    let engine = registry.factory("antigravity-acp");
    engine.probe_instance(&target).await.unwrap();
    assert_eq!(leases(), 1, "the launch holds its temp folder");
    // Idle: a new prepare drops it.
    registry.prepare("antigravity-acp".into()).await.unwrap();
    assert_eq!(leases(), 0, "an unused replaced launch is gone");
    // In use: kept until the session ends.
    let mut spec = probe_like_spec(&root);
    spec.instance = Some(target.clone());
    let session = engine.start(spec).await.expect("the mock agent starts");
    assert_eq!(leases(), 1);
    registry.prepare("antigravity-acp".into()).await.unwrap();
    assert_eq!(leases(), 1, "the running session keeps its launch");
    session.session.shutdown().await;
    drop(session);
    assert_eq!(leases(), 0, "the last session ended");
    // One cached factory per well-formed agent id; any other id never enters the cache.
    assert!(Arc::ptr_eq(&registry.factory("antigravity-acp"), &engine));
    assert!(!Arc::ptr_eq(
        &registry.factory("Not An Id"),
        &registry.factory("Not An Id")
    ));
}

fn probe_like_spec(cwd: &Path) -> goat2_engine_api::SessionSpec {
    use goat2_contracts::{EngineConfig, RuntimeMode};
    goat2_engine_api::SessionSpec::new(
        "t1".into(),
        EngineConfig {
            additional_workspace_roots: None,
            interaction_mode: None,
            provider_instance_id: "acp-antigravity-acp".into(),
            model_selection: ModelSelection {
                instance_id: "acp-antigravity-acp".into(),
                model: "default".into(),
                options: None,
            },
            runtime_mode: RuntimeMode::ApprovalRequired,
            cwd: cwd.to_string_lossy().into_owned(),
        },
        goat2_engine_api::McpEndpoint {
            url: String::new(),
            bearer_token: String::new(),
        },
    )
}

/// P2-M: two windows can pick the same registry instance id for two agents; the second add
/// must be refused instead of turning the first agent's instance (config, secrets, home) into
/// another agent. Re-adding the same agent stays an update.
#[tokio::test]
async fn an_instance_keeps_its_driver_and_agent() {
    let s = setup(&[]).await;
    command(&s.host, add_agent("example-agent")).await;
    let before = current_row(&s.host, "acp-example-agent");

    let mut other = add_agent("example-agent");
    if let ClientFrame::SetProviderInstance { acp_agent_id, .. } = &mut other {
        *acp_agent_id = Some("other-agent".into());
    }
    let refused = s.host.command(other).await.unwrap_err();
    assert_eq!(
        refused.reason,
        goat2_host::api::Reason::InvalidRequest.as_str()
    );
    assert_eq!(
        refused.message,
        "acp-example-agent already runs agent example-agent; it cannot become other-agent"
    );

    let mut codex = add_agent("example-agent");
    if let ClientFrame::SetProviderInstance {
        driver,
        acp_agent_id,
        ..
    } = &mut codex
    {
        *driver = "codex".into();
        *acp_agent_id = None;
    }
    let refused = s.host.command(codex).await.unwrap_err();
    assert_eq!(
        refused.message,
        "acp-example-agent uses driver acpRegistry; it cannot change to codex"
    );

    // Nothing changed, and the same agent can still be turned off and on again.
    let after = current_row(&s.host, "acp-example-agent");
    assert_eq!(after.driver, before.driver);
    assert_eq!(after.acp_agent_id, before.acp_agent_id);
    let mut off = add_agent("example-agent");
    if let ClientFrame::SetProviderInstance { enabled, .. } = &mut off {
        *enabled = false;
    }
    command(&s.host, off).await;
    command(&s.host, add_agent("example-agent")).await;

    // A built-in driver runs no agent: a stray acpAgentId stored on it does not lock it.
    let codex = |agent: Option<&str>, enabled: bool| ClientFrame::SetProviderInstance {
        req_id: "r".into(),
        client_request_id: key(),
        instance_id: "codex-2".into(),
        driver: "codex".into(),
        acp_agent_id: agent.map(Into::into),
        enabled,
        display_name: None,
        config: Default::default(),
        environment: Vec::new(),
        create_only: false,
        machine: None,
    };
    command(&s.host, codex(Some("stray"), true)).await;
    command(&s.host, codex(None, false)).await;
}

/// A project for `root` (created by the host, like Add project in the app).
async fn project(host: &Host, root: &Path) -> goat2_contracts::ProjectId {
    std::fs::create_dir_all(root).unwrap();
    command(
        host,
        ClientFrame::CreateProject {
            req_id: "r".into(),
            client_request_id: key(),
            title: goat2_contracts::ProjectText::parse("Sessions").unwrap(),
            workspace_root: Some(
                goat2_contracts::ProjectText::parse(&root.display().to_string()).unwrap(),
            ),
            create_workspace_root_if_missing: Some(false),
            default_model_selection: None,
            scripts: None,
            machine: None,
        },
    )
    .await
    .project_created
    .unwrap()
    .project
    .id
}

fn list_sessions(
    instance: &str,
    project_id: &goat2_contracts::ProjectId,
    cursor: Option<&str>,
) -> ClientFrame {
    ClientFrame::ListAcpRegistrySessions {
        req_id: "r".into(),
        client_request_id: key(),
        instance_id: instance.into(),
        project_id: project_id.clone(),
        cursor: cursor.map(Into::into),
        machine: None,
    }
}

/// The `session/list` requests the mock agent logged, as their cursors.
fn listed_cursors(log: &Path) -> Vec<Value> {
    std::fs::read_to_string(log)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|m| m["method"] == "session/list")
        .map(|m| m["params"]["cursor"].clone())
        .collect()
}

/// v1 `server.listAcpRegistrySessions` end to end: the frame reaches the instance's agent for the
/// project's folder, a 300-session agent page comes back as 256 plus a host token, the token's
/// page comes from the host's store without asking the agent again, and the agent's own cursor
/// then reaches the agent.
#[tokio::test]
async fn list_acp_registry_sessions_pages_through_the_host() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("requests.jsonl");
    let s = setup(&[
        ("GOAT_ACP_SESSION_LIST", "300".into()),
        ("GOAT_ACP_REQUEST_LOG_PATH", log.display().to_string()),
    ])
    .await;
    command(&s.host, prepare("example-agent")).await;
    command(&s.host, add_agent("example-agent")).await;
    row(&s.host, "acp-example-agent", settled).await;
    let folder = s.data.parent().unwrap().join("work");
    let project_id = project(&s.host, &folder).await;
    std::fs::write(&log, "").unwrap();

    let first = command(
        &s.host,
        list_sessions("acp-example-agent", &project_id, None),
    )
    .await
    .acp_sessions
    .expect("acpSessions");
    assert_eq!(first.sessions.len(), 256);
    assert_eq!(first.sessions[0].session_id, "s-0");
    assert_eq!(first.sessions[0].cwd, folder.display().to_string());
    assert_eq!(first.sessions[0].title.as_deref(), Some("Session 0"));
    assert!(first.can_load);
    let token = first.next_cursor.clone().expect("continuation token");
    assert_ne!(token, "agent-2");

    let second = command(
        &s.host,
        list_sessions("acp-example-agent", &project_id, Some(&token)),
    )
    .await
    .acp_sessions
    .unwrap();
    assert_eq!(second.sessions.len(), 44);
    assert_eq!(second.sessions[0].session_id, "s-256");
    assert_eq!(second.next_cursor.as_deref(), Some("agent-2"));
    assert_eq!(
        listed_cursors(&log),
        vec![Value::Null],
        "the token page came from the store"
    );

    let third = command(
        &s.host,
        list_sessions("acp-example-agent", &project_id, Some("agent-2")),
    )
    .await
    .acp_sessions
    .unwrap();
    let ids: Vec<&str> = third
        .sessions
        .iter()
        .map(|x| x.session_id.as_str())
        .collect();
    assert_eq!(ids, ["t-0", "t-1"]);
    assert_eq!(third.next_cursor, None);
    assert_eq!(listed_cursors(&log), vec![Value::Null, json!("agent-2")]);

    // Another project's folder never reads this one's token.
    let other = project(&s.host, &s.data.parent().unwrap().join("other")).await;
    let expired = s
        .host
        .command(list_sessions("acp-example-agent", &other, Some(&token)))
        .await
        .unwrap_err();
    assert_eq!(
        expired.reason,
        goat2_host::api::Reason::InvalidRequest.as_str()
    );
}

/// An agent that does not advertise `sessionCapabilities.list` is never asked: the command says
/// so (`not_available`) instead of an empty list. Unknown projects and instances are refused.
#[tokio::test]
async fn list_acp_registry_sessions_is_honest_about_unsupported_agents() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("requests.jsonl");
    let s = setup(&[("GOAT_ACP_REQUEST_LOG_PATH", log.display().to_string())]).await;
    command(&s.host, prepare("example-agent")).await;
    command(&s.host, add_agent("example-agent")).await;
    row(&s.host, "acp-example-agent", settled).await;
    let project_id = project(&s.host, &s.data.parent().unwrap().join("work")).await;

    let refused = s
        .host
        .command(list_sessions("acp-example-agent", &project_id, None))
        .await
        .unwrap_err();
    assert_eq!(
        refused.reason,
        goat2_host::api::Reason::NotAvailable.as_str()
    );
    assert_eq!(
        refused.message,
        "This ACP agent does not list its sessions."
    );
    assert!(listed_cursors(&log).is_empty(), "the agent was asked");

    let unknown_project = s
        .host
        .command(list_sessions(
            "acp-example-agent",
            &goat2_contracts::ProjectId::new("missing-project"),
            None,
        ))
        .await
        .unwrap_err();
    assert_eq!(
        unknown_project.message,
        "Project missing-project was not found."
    );
    let unknown_instance = s
        .host
        .command(list_sessions("acp-nope", &project_id, None))
        .await
        .unwrap_err();
    assert_eq!(
        unknown_instance.reason,
        goat2_host::api::Reason::ProviderNotFound.as_str()
    );
    let not_registry = s
        .host
        .command(list_sessions("codex", &project_id, None))
        .await
        .unwrap_err();
    assert_eq!(
        not_registry.reason,
        goat2_host::api::Reason::InvalidRequest.as_str()
    );
}

fn uninstall(agent_id: &str) -> ClientFrame {
    serde_json::from_value(json!({
        "type": "uninstall_acp_registry_managed_binary", "reqId": "r", "clientRequestId": key(),
        "agentId": agent_id
    }))
    .unwrap()
}

/// v1 server.uninstallAcpRegistryManagedBinary (AcpRegistrySupport.ts:1867-1957): a binary no
/// instance uses is removed; one an instance uses, or one prepared in the last 30 seconds, stays;
/// a malformed id is refused.
#[tokio::test]
async fn uninstalling_a_registry_binary_keeps_what_an_agent_still_uses() {
    let s = setup(&[]).await;
    let stale = s.data.join("tools/stale-agent/2.0.0/linux-x86_64/bin");
    std::fs::create_dir_all(&stale).unwrap();
    std::fs::write(stale.join("stale-agent"), "").unwrap();
    let removed = command(&s.host, uninstall("stale-agent"))
        .await
        .registry_uninstall
        .unwrap();
    assert_eq!(
        serde_json::to_value(&removed).unwrap(),
        json!({"agentId": "stale-agent", "removed": true})
    );
    assert!(!s.data.join("tools/stale-agent").exists());

    // Just prepared, then used by an instance: kept both times.
    command(&s.host, prepare("example-agent")).await;
    let kept = command(&s.host, uninstall("example-agent")).await;
    assert!(!kept.registry_uninstall.unwrap().removed);
    command(&s.host, add_agent("example-agent")).await;
    let used = command(&s.host, uninstall("example-agent")).await;
    assert!(!used.registry_uninstall.unwrap().removed);
    assert!(s.data.join("tools/example-agent").exists());

    let bad = s.host.command(uninstall("../escape")).await.unwrap_err();
    assert_eq!(bad.reason, goat2_host::api::Reason::InvalidRequest.as_str());
}
