use crate::HostMcp as _;
use std::sync::Arc;
use std::time::{Duration, Instant};

use goat2_contracts::{
    ClientFrame, MachineRef, ModelSelection, ProviderProbeResult, RuntimeMode, ServerProviderAuth,
    ServerProviderAuthStatus, ServerProviderModel, ServerProviderState, ThreadKind,
};

use super::*;
use crate::core::HostOptions;
use crate::cua::desk::HostDesk;
use crate::engine::fake::{FakeCall, FakeEngine, FakeScript};
use crate::stall::StallRecorder;
use crate::store::LaneAStore;

pub fn sample_probe() -> ProviderProbeResult {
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
        provider_sources: None,
        models: vec![ServerProviderModel {
            slug: "gpt-6.1-terra".to_owned(),
            name: "gpt-6.1-terra".to_owned(),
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
        checked_at: "2026-12-01T00:00:00Z".to_owned(),
        message: None,
    }
}

pub async fn make_host_with_desk_and_engine(
    cua_desk: Option<Arc<HostDesk>>,
    app_engine: Option<Arc<dyn crate::screen::app_port::AppEngine>>,
) -> (Host, FakeEngine, tempfile::TempDir) {
    make_host_with_forge(cua_desk, app_engine, None).await
}

pub async fn make_host_with_forge(
    cua_desk: Option<Arc<HostDesk>>,
    app_engine: Option<Arc<dyn crate::screen::app_port::AppEngine>>,
    forge: Option<crate::forge::host::ForgeHostConfig>,
) -> (Host, FakeEngine, tempfile::TempDir) {
    make_host_with_forge_in(cua_desk, app_engine, forge, None).await
}

pub async fn make_host_with_forge_in(
    cua_desk: Option<Arc<HostDesk>>,
    app_engine: Option<Arc<dyn crate::screen::app_port::AppEngine>>,
    forge: Option<crate::forge::host::ForgeHostConfig>,
    scratch: Option<&Path>,
) -> (Host, FakeEngine, tempfile::TempDir) {
    make_host_configured(cua_desk, app_engine, forge, scratch, |_| {}).await
}

/// [make_host] with the artifact store explicitly switched off.
pub async fn make_host_without_artifacts() -> (Host, FakeEngine, tempfile::TempDir) {
    make_host_configured(None, None, None, None, |opts| {
        opts.artifacts_store_enabled = Some(false);
    })
    .await
}

/// [make_host] with the artifact store switched on (GOAT Artifacts P1-B tests).
pub async fn make_host_with_artifacts() -> (Host, FakeEngine, tempfile::TempDir) {
    make_host_configured(None, None, None, None, |opts| {
        opts.artifacts_store_enabled = Some(true);
    })
    .await
}

/// [make_host] with a cloud agents runtime.
pub async fn make_host_with_cloud(
    runtime: Arc<dyn goat2_host_ports::cloud::CloudRuntimePort>,
) -> (Host, FakeEngine, tempfile::TempDir) {
    make_host_configured(None, None, None, None, |opts| {
        opts.cloud_runtime = Some(runtime);
    })
    .await
}

async fn make_host_configured(
    cua_desk: Option<Arc<HostDesk>>,
    app_engine: Option<Arc<dyn crate::screen::app_port::AppEngine>>,
    forge: Option<crate::forge::host::ForgeHostConfig>,
    scratch: Option<&Path>,
    configure: impl FnOnce(&mut HostOptions),
) -> (Host, FakeEngine, tempfile::TempDir) {
    let dir = match scratch {
        Some(path) => tempfile::Builder::new()
            .prefix("host-")
            .tempdir_in(path)
            .unwrap(),
        None => tempfile::tempdir().unwrap(),
    };
    let path = dir.path().to_path_buf();
    let mut opts = HostOptions {
        memory_sample: Duration::from_secs(3600),
        grant_wait: Duration::ZERO,
        // Plan's read-only enforcement is tested here behind the host switch (off by default, owner 2026-12-05).
        plan_mode_enabled: true,
        cua_desk,
        app_engine,
        forge,
        ..HostOptions::new(
            path.clone(),
            1,
            "ui-token".into(),
            path.display().to_string(),
        )
    };
    configure(&mut opts);
    let (store, _) = LaneAStore::open(&path).unwrap();
    let stall = StallRecorder::open(&path).unwrap();
    let codex = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    codex.set_probe(Ok(sample_probe()));
    let factories: BTreeMap<String, Arc<dyn crate::engine::EngineFactory>> = [(
        "codex".to_owned(),
        Arc::new(codex.clone()) as Arc<dyn crate::engine::EngineFactory>,
    )]
    .into();
    let host = Host::open_with_factories(opts, Arc::new(store), factories, stall).unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.set_machine(MachineRef {
        node_id: "local-dev".to_owned(),
        name: "Local Dev".to_owned(),
    });
    host.start(&[]).await.unwrap();
    host.command(ClientFrame::RefreshProviders {
        cwd: None,
        req_id: "init".to_owned(),
        client_request_id: "init-refresh".to_owned(),
        instance_id: None,
        refresh_models: Some(true),
        machine: None,
    })
    .await
    .unwrap();
    (host, codex, dir)
}

pub async fn make_host_with_desk(
    cua_desk: Option<Arc<HostDesk>>,
) -> (Host, FakeEngine, tempfile::TempDir) {
    make_host_with_desk_and_engine(cua_desk, None).await
}

pub async fn make_host() -> (Host, FakeEngine, tempfile::TempDir) {
    make_host_with_desk(None).await
}

/// Opens the data dir's store for a host a test restarts inside one runtime (a real restart is a
/// new process). `Host::shutdown()` aborts the previous host's tasks without awaiting them, so its
/// thread actors, the 500 ms card flusher and the memory sampler, each holding a host clone, can
/// still hold its store, and the file lock, until the runtime drops them a few scheduler turns
/// later. Wait for that, bounded, instead of failing with `Locked` (seen under `cargo test
/// --workspace` load). A holder that outlives the deadline still fails.
pub async fn reopen_store(root: &std::path::Path) -> LaneAStore {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        match LaneAStore::open(root) {
            Ok((store, _)) => return store,
            Err(crate::store::StoreError::Locked) if tokio::time::Instant::now() < deadline => {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            Err(e) => panic!("open store: {e:?}"),
        }
    }
}

pub async fn start_thread_with_parent_and_mode(
    host: &Host,
    codex: &FakeEngine,
    key: &str,
    cwd: &str,
    parent: Option<ThreadId>,
    text: &str,
    runtime_mode: RuntimeMode,
) -> (ThreadId, Caller) {
    let id = host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
            context_records: None,
            interaction_mode: None,
            attachments: None,
            machine: None,
            req_id: "r".into(),
            client_request_id: key.into(),
            kind: if parent.is_some() {
                ThreadKind::Worker
            } else {
                ThreadKind::User
            },
            title: Some(key.into()),
            bot_id: None,
            parent,
            side_chat_of: None,
            model_selection: Some(ModelSelection {
                instance_id: "codex".into(),
                model: "gpt-6.1-terra".into(),
                options: None,
            }),
            runtime_mode: Some(runtime_mode),
            cwd: Some(cwd.into()),
            text: Some(text.into()),
            mode: None,
            workspace_strategy: None,
            project_id: None,
        })
        .await
        .unwrap()
        .thread_id
        .unwrap();

    let start = Instant::now();
    let token = loop {
        let token = codex.calls().into_iter().rev().find_map(|c| match c {
            FakeCall::Start {
                thread_id,
                mcp_token,
                ..
            } if thread_id == id => Some(mcp_token),
            _ => None,
        });
        if let Some(token) = token {
            break token;
        }
        assert!(start.elapsed() < Duration::from_secs(10));
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    let grant = host.mcp().grant(&token).expect("token valid");
    let start = Instant::now();
    let caller = loop {
        if let Ok(c) = host.mcp().caller(&grant).await {
            break c;
        }
        assert!(start.elapsed() < Duration::from_secs(10));
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    (id, caller)
}

pub async fn start_thread_with_mode(
    host: &Host,
    codex: &FakeEngine,
    key: &str,
    cwd: &str,
    runtime_mode: RuntimeMode,
) -> (ThreadId, Caller) {
    let id = host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
            context_records: None,
            interaction_mode: None,
            attachments: None,
            machine: None,
            req_id: "r".into(),
            client_request_id: key.into(),
            kind: ThreadKind::User,
            title: Some(key.into()),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            model_selection: Some(ModelSelection {
                instance_id: "codex".into(),
                model: "gpt-6.1-terra".into(),
                options: None,
            }),
            runtime_mode: Some(runtime_mode),
            cwd: Some(cwd.into()),
            text: Some("hello".into()),
            mode: None,
            workspace_strategy: None,
            project_id: None,
        })
        .await
        .unwrap()
        .thread_id
        .unwrap();

    let start = Instant::now();
    let token = loop {
        let token = codex.calls().into_iter().rev().find_map(|c| match c {
            FakeCall::Start {
                thread_id,
                mcp_token,
                ..
            } if thread_id == id => Some(mcp_token),
            _ => None,
        });
        if let Some(token) = token {
            break token;
        }
        assert!(start.elapsed() < Duration::from_secs(10));
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    let grant = host.mcp().grant(&token).expect("token valid");
    let start = Instant::now();
    let caller = loop {
        if let Ok(c) = host.mcp().caller(&grant).await {
            break c;
        }
        assert!(start.elapsed() < Duration::from_secs(10));
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    (id, caller)
}

pub async fn start_thread_with_options(
    host: &Host,
    codex: &FakeEngine,
    key: &str,
    cwd: &str,
    runtime_mode: RuntimeMode,
    options: Option<Vec<goat2_contracts::ProviderOptionSelection>>,
    interaction_mode: Option<goat2_contracts::ProviderInteractionMode>,
) -> (ThreadId, Caller) {
    start_thread_in_project(
        host,
        codex,
        key,
        cwd,
        runtime_mode,
        options,
        interaction_mode,
        None,
    )
    .await
}

/// [start_thread_with_options] for a thread that belongs to `project_id` (the project must exist).
#[allow(clippy::too_many_arguments)] // reason: a test helper spelling out StartThread's options
pub async fn start_thread_in_project(
    host: &Host,
    codex: &FakeEngine,
    key: &str,
    cwd: &str,
    runtime_mode: RuntimeMode,
    options: Option<Vec<goat2_contracts::ProviderOptionSelection>>,
    interaction_mode: Option<goat2_contracts::ProviderInteractionMode>,
    project_id: Option<goat2_contracts::ProjectId>,
) -> (ThreadId, Caller) {
    let id = host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
            context_records: None,
            interaction_mode,
            attachments: None,
            machine: None,
            req_id: "r".into(),
            client_request_id: key.into(),
            kind: ThreadKind::User,
            title: Some(key.into()),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            model_selection: Some(ModelSelection {
                instance_id: "codex".into(),
                model: "gpt-6.1-terra".into(),
                options,
            }),
            runtime_mode: Some(runtime_mode),
            cwd: Some(cwd.into()),
            text: Some("hello".into()),
            mode: None,
            workspace_strategy: None,
            project_id,
        })
        .await
        .unwrap()
        .thread_id
        .unwrap();

    let start = Instant::now();
    let token = loop {
        let token = codex.calls().into_iter().rev().find_map(|c| match c {
            FakeCall::Start {
                thread_id,
                mcp_token,
                ..
            } if thread_id == id => Some(mcp_token),
            _ => None,
        });
        if let Some(token) = token {
            break token;
        }
        assert!(start.elapsed() < Duration::from_secs(10));
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    let grant = host.mcp().grant(&token).expect("token valid");
    let start = Instant::now();
    let caller = loop {
        if let Ok(c) = host.mcp().caller(&grant).await {
            break c;
        }
        assert!(start.elapsed() < Duration::from_secs(10));
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    (id, caller)
}
