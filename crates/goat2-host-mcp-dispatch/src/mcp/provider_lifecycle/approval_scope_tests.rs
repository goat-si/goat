//! Fail-first adversarial security tests for target-scoped standing approvals (#6413):
//! - `machine.forget`: approving machine A must NEVER authorize machine B.
//! - `provider.remove` / `provider.logout` / `provider.install (remove)`: approving instance A
//!   must NEVER authorize instance B (both local and remote).

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{
    ClientFrame, MachineRef, ProviderProbeResult, RequestId, RequestOutcome, RuntimeMode,
    ServerProviderAuth, ServerProviderAuthStatus, ServerProviderModel, ServerProviderState,
    ThreadId,
};
use goat2_host_ports::mcp::provider_lifecycle::{gate_policy_spec, pre_key_gate_target};
use serde_json::json;

use super::handle_host;
use crate::HostMcp as _;
use crate::api::{ErrorCode, MachineForgetArgs, McpHost, SurfaceResult, WsHost};
use crate::control::gate::authorize_control_write;
use crate::core::{Host, HostOptions};
use crate::engine::fake::{FakeEngine, FakeScript};
use crate::mcp::extra_dispatch::test_support::start_thread_with_mode;
use crate::stall::StallRecorder;
use crate::store::LaneAStore;

fn ready_probe() -> ProviderProbeResult {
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
            is_default: Some(true),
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

pub(super) async fn make_test_host() -> (Host, FakeEngine, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    let opts = HostOptions {
        memory_sample: Duration::from_secs(3600),
        grant_wait: Duration::ZERO,
        plan_mode_enabled: true,
        ..HostOptions::new(
            path.clone(),
            1,
            "ui-token".into(),
            path.display().to_string(),
        )
    };
    let (store, _) = LaneAStore::open(&path).unwrap();
    let stall = StallRecorder::open(&path).unwrap();
    let codex = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    codex.set_probe(Ok(ready_probe()));
    let claude = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    claude.set_probe(Ok(ready_probe()));
    let opencode = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    opencode.set_probe(Ok(ready_probe()));
    let factories: BTreeMap<String, Arc<dyn crate::engine::EngineFactory>> = [
        (
            "codex".to_owned(),
            Arc::new(codex.clone()) as Arc<dyn crate::engine::EngineFactory>,
        ),
        (
            "claude".to_owned(),
            Arc::new(claude) as Arc<dyn crate::engine::EngineFactory>,
        ),
        (
            "opencode".to_owned(),
            Arc::new(opencode) as Arc<dyn crate::engine::EngineFactory>,
        ),
    ]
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

async fn resolve_approval(
    host: &Host,
    thread_id: &ThreadId,
    request_id: &str,
    outcome: RequestOutcome,
) {
    host.command(ClientFrame::ResolveRequest {
        machine: None,
        req_id: format!("res-{request_id}"),
        client_request_id: format!("res-{request_id}"),
        thread_id: thread_id.clone(),
        request_id: RequestId::new(request_id),
        outcome,
        text: None,
        answers: None,
        option_id: None,
    })
    .await
    .expect("resolve approval request");
}

fn needs_human_id(res: SurfaceResult, expected_path: &str) -> String {
    match res {
        SurfaceResult::NeedsHuman { handoff, .. } => {
            assert_eq!(handoff.target_path, expected_path);
            assert!(
                handoff.handoff_id.starts_with("grant_"),
                "expected grant_* handoff id, got {}",
                handoff.handoff_id
            );
            handoff.handoff_id
        }
        other => panic!("expected NeedsHuman for {expected_path}, got {other:?}"),
    }
}

#[tokio::test]
async fn machine_forget_standing_approval_is_isolated_per_machine() {
    let (host, codex, dir) = make_test_host().await;
    let cwd = dir.path().display().to_string();
    let (tid, caller) =
        start_thread_with_mode(&host, &codex, "mf-scope", &cwd, RuntimeMode::Auto).await;

    // Missing target must fail closed without opening an unscoped approval grant.
    let err = authorize_control_write(&host, &caller, "machine.forget", None)
        .await
        .expect_err("unscoped machine.forget must fail closed");
    assert!(
        matches!(
            err,
            SurfaceResult::Error { ref error } if error.code == ErrorCode::InvalidRequest
        ),
        "expected InvalidRequest for unscoped machine.forget, got {err:?}"
    );

    // Approving machine-a authorizes machine-a...
    let req_a = needs_human_id(
        host.mcp()
            .machine_forget(
                &caller,
                MachineForgetArgs {
                    node_id: "machine-a".to_owned(),
                    client_request_id: "forget-a".to_owned(),
                },
            )
            .await,
        "machine.forget",
    );
    resolve_approval(&host, &tid, &req_a, RequestOutcome::Accept).await;
    let res_a = host
        .mcp()
        .machine_forget(
            &caller,
            MachineForgetArgs {
                node_id: "machine-a".to_owned(),
                client_request_id: "forget-a".to_owned(),
            },
        )
        .await;
    assert!(
        matches!(
            res_a,
            SurfaceResult::Error { ref error }
                if error.code == ErrorCode::Unavailable && error.reason == "not_available"
        ),
        "approved machine-a must pass gate and reach command: {res_a:?}"
    );

    // ...and MUST NOT pre-approve machine-b in the same run!
    let req_b = needs_human_id(
        host.mcp()
            .machine_forget(
                &caller,
                MachineForgetArgs {
                    node_id: "machine-b".to_owned(),
                    client_request_id: "forget-b".to_owned(),
                },
            )
            .await,
        "machine.forget",
    );
    assert_ne!(req_a, req_b);
}

#[tokio::test]
async fn local_provider_remove_logout_and_install_remove_isolate_instances() {
    let (host, codex, dir) = make_test_host().await;
    let cwd = dir.path().display().to_string();
    let (tid, caller) =
        start_thread_with_mode(&host, &codex, "prov-scope", &cwd, RuntimeMode::Auto).await;

    // 1. provider.remove: approving "claude" allows "claude" but MUST NOT authorize "opencode".
    let rm_a_args = json!({ "instanceId": "claude", "clientRequestId": "rm-a" });
    let rm_b_args = json!({ "instanceId": "opencode", "clientRequestId": "rm-b" });
    let rm_req_a = needs_human_id(
        handle_host(&host, &caller, "provider.remove", rm_a_args.clone())
            .await
            .unwrap(),
        "provider.remove",
    );
    resolve_approval(&host, &tid, &rm_req_a, RequestOutcome::Accept).await;
    let rm_a_after = handle_host(&host, &caller, "provider.remove", rm_a_args)
        .await
        .unwrap();
    assert!(
        !matches!(rm_a_after, SurfaceResult::NeedsHuman { .. }),
        "approved provider.remove(claude) must pass gate: {rm_a_after:?}"
    );
    let rm_req_b = needs_human_id(
        handle_host(&host, &caller, "provider.remove", rm_b_args)
            .await
            .unwrap(),
        "provider.remove",
    );
    assert_ne!(rm_req_a, rm_req_b);

    // 2. provider.logout: approving "claude" allows "claude" but MUST NOT authorize "opencode".
    let lo_a_args = json!({ "instanceId": "claude", "clientRequestId": "lo-a" });
    let lo_b_args = json!({ "instanceId": "opencode", "clientRequestId": "lo-b" });
    let lo_req_a = needs_human_id(
        handle_host(&host, &caller, "provider.logout", lo_a_args.clone())
            .await
            .unwrap(),
        "provider.logout",
    );
    resolve_approval(&host, &tid, &lo_req_a, RequestOutcome::Accept).await;
    let lo_a_after = handle_host(&host, &caller, "provider.logout", lo_a_args)
        .await
        .unwrap();
    assert!(
        !matches!(lo_a_after, SurfaceResult::NeedsHuman { .. }),
        "approved provider.logout(claude) must pass gate: {lo_a_after:?}"
    );
    let lo_req_b = needs_human_id(
        handle_host(&host, &caller, "provider.logout", lo_b_args)
            .await
            .unwrap(),
        "provider.logout",
    );
    assert_ne!(lo_req_a, lo_req_b);

    // 3. provider.install (action: "remove"): approving "claude" allows "claude" but MUST NOT
    //    authorize "opencode".
    let ir_a_args = json!({
        "instanceId": "claude",
        "action": "remove",
        "clientRequestId": "ir-a"
    });
    let ir_b_args = json!({
        "instanceId": "opencode",
        "action": "remove",
        "clientRequestId": "ir-b"
    });
    let ir_req_a = needs_human_id(
        handle_host(&host, &caller, "provider.install", ir_a_args.clone())
            .await
            .unwrap(),
        "provider.install",
    );
    resolve_approval(&host, &tid, &ir_req_a, RequestOutcome::Accept).await;
    let ir_a_after = handle_host(&host, &caller, "provider.install", ir_a_args)
        .await
        .unwrap();
    assert!(
        !matches!(ir_a_after, SurfaceResult::NeedsHuman { .. }),
        "approved provider.install(remove, claude) must pass gate: {ir_a_after:?}"
    );
    let ir_req_b = needs_human_id(
        handle_host(&host, &caller, "provider.install", ir_b_args)
            .await
            .unwrap(),
        "provider.install",
    );
    assert_ne!(ir_req_a, ir_req_b);
}

#[tokio::test]
async fn remote_provider_remove_logout_and_install_remove_scopes_isolate_instances_and_fail_closed()
{
    let (host, codex, dir) = make_test_host().await;
    let cwd = dir.path().display().to_string();
    let (tid, caller) =
        start_thread_with_mode(&host, &codex, "prov-remote", &cwd, RuntimeMode::Auto).await;

    // Unscoped targets must fail closed across all three destructive provider actions.
    for (path, bad_target) in [
        ("provider.remove", None),
        ("provider.remove", Some("host:node-1:Node1")),
        ("provider.logout", None),
        ("provider.logout", Some("host:node-1:Node1")),
        ("provider.install", Some("remove:local")),
        ("provider.install", Some("remove:host:node-1:Node1")),
    ] {
        assert!(
            gate_policy_spec(path, bad_target, "settings.write").is_err(),
            "unscoped target {bad_target:?} for {path} must fail closed"
        );
    }

    // Pre-key targets carry instanceId for both local and remote calls.
    assert_eq!(
        pre_key_gate_target("provider.remove", &json!({ "instanceId": "codex" })),
        Some(Some("instance:codex".to_owned()))
    );
    assert_eq!(
        pre_key_gate_target(
            "provider.logout",
            &json!({ "instanceId": "claude", "host": "node-1" })
        ),
        Some(Some("instance:claude|mcp_host:node-1".to_owned()))
    );
    assert_eq!(
        pre_key_gate_target(
            "provider.install",
            &json!({ "instanceId": "codex", "action": "remove" })
        ),
        Some(Some("remove:instance:codex".to_owned()))
    );
    assert_eq!(
        pre_key_gate_target(
            "provider.install",
            &json!({ "instanceId": "codex", "action": "remove", "host": "node-1" })
        ),
        Some(Some("remove:instance:codex|mcp_host:node-1".to_owned()))
    );

    // Approving instance A on remote node-1 must allow A on node-1 and MUST NOT allow B on node-1.
    for (path, target_a, target_b) in [
        (
            "provider.remove",
            "instance:codex|host:node-1:Node1",
            "instance:claude|host:node-1:Node1",
        ),
        (
            "provider.logout",
            "instance:codex|host:node-1:Node1",
            "instance:claude|host:node-1:Node1",
        ),
        (
            "provider.install",
            "remove:instance:codex|host:node-1:Node1",
            "remove:instance:claude|host:node-1:Node1",
        ),
    ] {
        let req_a = needs_human_id(
            authorize_control_write(&host, &caller, path, Some(target_a))
                .await
                .expect_err("first call asks for approval"),
            path,
        );
        resolve_approval(&host, &tid, &req_a, RequestOutcome::Accept).await;
        authorize_control_write(&host, &caller, path, Some(target_a))
            .await
            .expect("approved remote instance A passes");
        let req_b = needs_human_id(
            authorize_control_write(&host, &caller, path, Some(target_b))
                .await
                .expect_err("approving remote instance A must never authorize remote instance B"),
            path,
        );
        assert_ne!(req_a, req_b);
    }

    // Full-access default remains preserved for the 3 provider lifecycle gates, while trust-root
    // `machine.forget` intentionally requires explicit human approval in every runtime mode
    // (2026-12-29 owner decision, gate.rs).
    let (_full_tid, full_caller) =
        start_thread_with_mode(&host, &codex, "full-default", &cwd, RuntimeMode::FullAccess).await;
    let forget_req = needs_human_id(
        authorize_control_write(&host, &full_caller, "machine.forget", Some("machine-a"))
            .await
            .expect_err("trust-root machine.forget must still require approval in full-access"),
        "machine.forget",
    );
    assert!(!forget_req.is_empty());
    for (path, target) in [
        ("provider.remove", Some("instance:codex")),
        ("provider.logout", Some("instance:codex")),
        ("provider.install", Some("remove:instance:codex")),
    ] {
        authorize_control_write(&host, &full_caller, path, target)
            .await
            .expect("full-access must preserve direct execution");
    }
}
