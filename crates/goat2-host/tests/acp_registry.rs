//! ACP registry agents through the host's command path, offline: v1 `server.searchAcpRegistry`,
//! `server.prepareAcpRegistryAgent`, `server.acceptAcpRegistryUrlAuth` (ws.ts:2062-2088) and the
//! `acpRegistry` driver. The registry index is served from memory, v1's fake npm
//! (`goat2-engine-acp/src/registry/testing/npm.fixture.sh`) installs the agent, and the installed
//! command runs the mock ACP agent (`goat2-host-acp-mock-agent`). Waits await the host's own
//! subscriptions (providers list, thread lines); nothing sleeps or polls.
#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use goat2_contracts::{
    ClientFrame, LogEvent, ModelSelection, RunOutcome, ServerProviderEntry, ServerProviderState,
    ThreadId, ThreadKind,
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
    host: Host,
    data: PathBuf,
    npm_log: PathBuf,
    _dir: tempfile::TempDir,
}

/// A host with the fake engine as Codex and the registry source on the fake index and npm. The
/// agent npm installs is the mock agent run with `scenario` (plus MCP over ACP, which needs no bridge binary).
async fn setup(scenario: &[(&str, String)]) -> Setup {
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
    let environment = [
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
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.set_acp_registry(registry);
    host.start(&[]).await.unwrap();
    // The first list (every instance probed once), as the first subscription asks for it.
    let mut list = host.watch_providers();
    command(&host, refresh(None)).await;
    list.wait_for(Option::is_some).await.unwrap();
    Setup {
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
        req_id: "r".into(),
        client_request_id: key(),
        instance_id: instance.map(Into::into),
        refresh_models: None,
    }
}

fn search(query: &str) -> ClientFrame {
    ClientFrame::SearchAcpRegistry {
        req_id: "r".into(),
        client_request_id: key(),
        query: query.into(),
        limit: Some(20),
    }
}

fn prepare(agent_id: &str) -> ClientFrame {
    ClientFrame::PrepareAcpRegistryAgent {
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
    }
}

fn accept(instance: &str, elicitation_id: &str) -> ClientFrame {
    ClientFrame::AcceptAcpRegistryUrlAuth {
        req_id: "r".into(),
        client_request_id: key(),
        instance_id: instance.into(),
        elicitation_id: elicitation_id.into(),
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
            req_id: "r".into(),
            client_request_id: key(),
            kind: ThreadKind::User,
            title: Some("registry".into()),
            bot_id: None,
            parent: None,
            model_selection: ModelSelection {
                instance_id: instance.into(),
                model: "mock-default".into(),
                options: None,
            },
            runtime_mode: None,
            cwd: None,
            text: Some(text.into()),
            mode: None,
        },
    )
    .await
    .thread_id
    .unwrap()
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
        e.probe.auth.action.is_some()
    })
    .await;
    let action = waiting.probe.auth.action.unwrap();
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
    // The agent answers session/new once it has the consent; the row is checked again.
    let done = row(&s.host, "acp-example-agent", |e| {
        e.probe.auth.action.is_none() && checked(e)
    })
    .await;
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
    let waiting = row(&s.host, "acp-example-agent", |e| {
        e.probe.auth.action.is_some()
    })
    .await;
    let action = waiting.probe.auth.action.unwrap();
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
