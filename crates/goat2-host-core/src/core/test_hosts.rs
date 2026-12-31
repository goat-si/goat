// discipline-allow: test-bloat-ratio start_solo_hub moved from bot/commands/tests/auto_roster.rs so actor tests share it
//! Hosts for tests: a whole [Host] over a scratch data dir with the fake Codex engine signed in and ready
//! (host-core's tests and goat2-host-mcp-dispatch's, through the test-support feature).

use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{
    ClientFrame, MachineRef, ModelSelection, ProviderProbeResult, ServerProviderAuth,
    ServerProviderAuthStatus, ServerProviderModel, ServerProviderState,
};

use crate::api::WsHost;
use crate::core::{Host, HostOptions};
use crate::engine::fake::{FakeEngine, FakeScript};
use crate::stall::StallRecorder;
use crate::store::LaneAStore;

/// The model the fake Codex engine reports.
pub const MODEL: &str = "gpt-6.1-terra";

pub fn selection() -> ModelSelection {
    ModelSelection {
        instance_id: "codex".into(),
        model: MODEL.into(),
        options: None,
    }
}

pub async fn make_host() -> (Host, tempfile::TempDir) {
    let (host, dir, _) = make_host_with(
        |_| {},
        FakeScript {
            auto_finish: false,
            ..FakeScript::default()
        },
    )
    .await;
    (host, dir)
}

/// [make_host] with its options adjusted and the fake engine's script, keeping the engine's
/// control handle.
pub async fn make_host_with(
    configure: impl FnOnce(&mut HostOptions),
    script: FakeScript,
) -> (Host, tempfile::TempDir, FakeEngine) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    let mut opts = HostOptions {
        memory_sample: Duration::from_secs(3600),
        grant_wait: Duration::ZERO,
        ..HostOptions::new(
            path.clone(),
            1,
            "ui-token".into(),
            path.display().to_string(),
        )
    };
    let (store, _) = LaneAStore::open(&path).unwrap();
    let stall = StallRecorder::open(&path).unwrap();
    configure(&mut opts);
    let codex = FakeEngine::new(script);
    codex.set_probe(Ok(ProviderProbeResult {
        slash_commands: None,
        skills: None,
        installed: true,
        version: Some("1.0.0".into()),
        installed_version: None,
        cli: None,
        binary_path: None,
        status: ServerProviderState::Ready,
        auth: ServerProviderAuth::with_status(ServerProviderAuthStatus::Authenticated),
        models: vec![
            serde_json::from_value::<ServerProviderModel>(serde_json::json!({
                "slug": MODEL, "name": MODEL, "isCustom": false,
                "supportsTextGeneration": true
            }))
            .unwrap(),
        ],
        catalog_freshness: None,
        catalog_fetched_at: None,
        provider_sources: None,
        checked_at: "2026-12-01T00:00:00Z".into(),
        message: None,
    }));
    let factories: std::collections::BTreeMap<String, Arc<dyn crate::engine::EngineFactory>> = [(
        "codex".to_owned(),
        Arc::new(codex.clone()) as Arc<dyn crate::engine::EngineFactory>,
    )]
    .into();
    let host = Host::open_with_factories(opts, Arc::new(store), factories, stall).unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.set_machine(MachineRef {
        node_id: "local-dev".into(),
        name: "Local Dev".into(),
    });
    host.start(&[]).await.unwrap();
    host.command(ClientFrame::RefreshProviders {
        cwd: None,
        machine: None,
        req_id: "init".into(),
        client_request_id: "init-refresh".into(),
        instance_id: None,
        refresh_models: Some(true),
    })
    .await
    .unwrap();
    (host, dir, codex)
}

/// Makes `host` a Hub-managed solo owner whose roster holds its main bot.
#[cfg(test)]
pub(crate) async fn start_solo_hub(
    host: &Host,
    dir: &std::path::Path,
) -> Arc<crate::control_plane::ControlPlaneHandle> {
    use crate::control_plane::{ControlPlaneConfig, ControlPlaneHandle};
    use goat2_control::state::{Command, HUB_ENTRY_VERSION, HubCommand, Response};
    let here = host.this_machine().unwrap().node_id;
    let cp = ControlPlaneHandle::start(ControlPlaneConfig::from_env(dir.into(), here.clone()))
        .await
        .unwrap();
    let node = cp.node().unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(15), async {
        while !node
            .read(|s| {
                s.home.as_ref() == Some(&here) && s.entry_format_of(node.id()) >= HUB_ENTRY_VERSION
            })
            .await
        {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("auto solo bootstrap");
    let claim = Command::PoolMainClaim {
        machine: here.clone(),
        bot_id: "goat".into(),
        node: node.id(),
    };
    assert!(matches!(
        node.propose(claim).await.unwrap().1,
        Response::PoolMain { won: true, .. }
    ));
    let init = HubCommand::Initialize {
        owner: here.clone(),
        node: node.id(),
        roster: [(format!("{here}/goat"), "goat".into())].into(),
    };
    assert!(matches!(
        node.propose(init.into()).await.unwrap().1,
        Response::HubApplied { .. }
    ));
    assert!(host.control_plane_slot().set(cp.clone()).is_ok());
    cp
}
