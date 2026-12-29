//! Unit and end-to-end host tests for the control-plane module (`control/*`):
//! per-path `settings.write` approval gating, `full-access` bypass, settings allowlist &
//! secret redaction, provider management, and machine control handlers.

use crate::HostMcp as _;
use std::sync::Arc;
use std::time::{Duration, Instant};

use goat2_contracts::{
    ClientFrame, LogEvent, MachineInterest, MachineRef, ModelSelection, ProviderProbeResult,
    RequestKind, RequestOrigin, RequestOutcome, RuntimeMode, ServerProviderAuth,
    ServerProviderAuthStatus, ServerProviderModel, ServerProviderState, ThreadId, ThreadKind,
};
use serde_json::{Map, Value, json};

use crate::api::{
    Caller, EnvironmentSettingsReadArgs, EnvironmentSettingsUpdateArgs, ErrorCode,
    MachineConnectArgs, MachineForgetArgs, MachineStatusArgs, MachineTrustArgs, McpHost,
    ProviderCheckArgs, ProviderSetDefaultArgs, ProviderSetEnabledArgs, ProviderUseArgs,
    SurfaceResult, WsHost,
};
use crate::core::{Host, HostOptions};
use crate::engine::fake::{FakeCall, FakeEngine, FakeScript};
use crate::stall::StallRecorder;
use crate::store::LaneAStore;

mod control_approval;
mod control_plane;
mod secret_fetch;
#[cfg(unix)]
mod vault_fence_sessions;

const VALID_PEN_NODE_ID: &str = "abcdefghijklmnopqrstuvwxyz";
const SAMPLE_TOKEN: &str = "sk-ant-api03-secretvalue1234567890abcdef";

#[tokio::test]
async fn mcp_and_diagnostics_preserve_generated_ids() {
    let (host, _, _dir) = make_host(sample_probe(None, vec![])).await;
    // 10,000 each: bot (bot/registry.rs), thread (thread-store/fsutil.rs),
    // project (projects/clone_tracker.rs), request and run (core/actor.rs), and
    // temporary branch (worktree/prepare.rs), including its flattened form.
    // The thread, project, and branch generators are private, so use their
    // identical UUID expressions here. A generated worktree folder is different:
    // it includes arbitrary branch text and is not an exempt identifier grammar.
    let mut responses = Vec::with_capacity(70_001);
    for _ in 0..10_000 {
        let branch = format!("goat/{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
        for (kind, id) in [
            ("bot", crate::util::new_id("bot")),
            ("thread", uuid::Uuid::new_v4().to_string()),
            (
                "project",
                format!("project_{}", uuid::Uuid::new_v4().simple()),
            ),
            ("request", crate::util::new_id("req")),
            ("run", crate::util::new_id("run")),
            ("branch", branch.clone()),
            ("flat-branch", branch.replace('/', "-")),
        ] {
            let message = format!("{kind} {id} not found");
            assert_eq!(crate::secrets::redact::redact_diagnostic(&message), message);
            responses.push(json!({"id": id, "message": message}));
        }
    }
    let collision = "aaaa4111-1111-1111-1111-aaaaaaaaaaaa";
    responses.push(json!({"id": collision, "message": format!("thread {collision} is busy")}));
    let expected = json!({"items": responses});
    let mut actual = expected.clone();
    super::redact_host_value(&host, &mut actual);
    assert_eq!(actual, expected);
    assert_eq!(
        crate::secrets::redact::redact_diagnostic(&format!("thread {collision} is busy")),
        format!("thread {collision} is busy")
    );
}

#[tokio::test]
async fn worktree_names_follow_card_redaction() {
    let (host, _, _dir) = make_host(sample_probe(None, vec![])).await;
    for (branch, repository, name, redacted) in [
        // Even a generated branch's folder hash can coincidentally look like a card.
        (
            "goat/1b5278fd",
            "/repo",
            "goat-1b5278fd-aa38419898402456",
            "goat-1b5278fd-aa[REDACTED]",
        ),
        // A person-supplied branch can itself contain a card number.
        (
            "card-4111111111111111",
            "/repo0",
            "card-4111111111111111-dff95df62543265d",
            "card-[REDACTED]-dff95df62543265d",
        ),
    ] {
        assert_eq!(
            crate::worktree::names::generated_worktree_name(branch, repository),
            name
        );
        let message = format!("worktree {name} not found");
        let expected_message = format!("worktree {redacted} not found");
        assert_eq!(
            crate::secrets::redact::redact_diagnostic(&message),
            expected_message
        );
        let mut actual = json!({"id": name, "message": message});
        super::redact_host_value(&host, &mut actual);
        assert_eq!(actual, json!({"id": redacted, "message": expected_message}));
    }
}

fn sample_probe(message: Option<&str>, models: Vec<ServerProviderModel>) -> ProviderProbeResult {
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
        models,
        catalog_freshness: None,
        catalog_fetched_at: None,
        checked_at: "2026-12-01T00:00:00Z".to_owned(),
        message: message.map(str::to_owned),
    }
}

fn sample_model(slug: &str, legacy: Option<bool>) -> ServerProviderModel {
    ServerProviderModel {
        slug: slug.to_owned(),
        name: slug.to_owned(),
        short_name: None,
        sub_provider: None,
        aliases: None,
        badge: None,
        is_custom: false,
        is_default: None,
        is_legacy: legacy,
        supports_text_generation: Some(true),
        capabilities: None,
    }
}

async fn make_host(probe: ProviderProbeResult) -> (Host, FakeEngine, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    let opts = HostOptions {
        memory_sample: Duration::from_secs(3600),
        grant_wait: Duration::ZERO,
        // Plan's read-only enforcement is tested here behind the host switch (off by default, owner 2026-12-05).
        plan_mode_enabled: true,
        ..HostOptions::new(
            path.clone(),
            1,
            "ui-token".into(),
            path.display().to_string(),
        )
        .with_peer_tools(Arc::new(crate::McpDispatch))
    };
    let (store, _) = LaneAStore::open(&path).unwrap();
    let stall = StallRecorder::open(&path).unwrap();
    let codex = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    codex.set_probe(Ok(probe));
    let factories: std::collections::BTreeMap<String, Arc<dyn crate::engine::EngineFactory>> = [(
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

async fn start_person_run(
    host: &Host,
    codex: &FakeEngine,
    key: &str,
    mode: RuntimeMode,
    cwd: &str,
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
            runtime_mode: Some(mode),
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
        assert!(
            start.elapsed() < Duration::from_secs(30),
            "engine never started"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    let grant = host.mcp().grant(&token).expect("token valid");
    let start = Instant::now();
    let caller = loop {
        match host.mcp().caller(&grant).await {
            Ok(caller) => break caller,
            Err(_) if start.elapsed() < Duration::from_secs(30) => {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            Err(err) => panic!("no active run: {err:?}"),
        }
    };
    (id, caller)
}

/// A run that no person started, with the engine of `like`.
pub(crate) async fn unattended_run(host: &Host, like: &ThreadId) -> Caller {
    use crate::core::actor::{Msg, NewInput};
    use crate::core::commands::{NewThread, ask, create_thread};
    let person = host.store().card(like).unwrap();
    let thread = NewThread {
        kind: goat2_contracts::ThreadKind::User,
        title: "scheduled".into(),
        bot_id: None,
        parent: None,
        launched_by: None,
        bot_work_kind: None,
        side_chat_of: None,
        engine: person.engine,
        project_id: None,
    };
    let id = create_thread(host, None, thread).unwrap().id;
    let input = NewInput {
        caller_run: None,
        from: goat2_contracts::InputSource::System,
        created_by: None,
        sender_thread_id: None,
        creation_source: None,
        text: "scheduled".into(),
        attachments: Vec::new(),
        context_records: Vec::new(),
        mode: None,
        client_request_id: "fire_cloud".into(),
        kind: None,
        source: None,
        request_hash: None,
        target_boundary: None,
        model_override: None,
        quoted_message: None,
        trigger: None,
    };
    ask(host, &id, |tx| Msg::Input(input, tx)).await.unwrap();
    let limit = std::time::Duration::from_secs(10);
    let live = async {
        loop {
            let runtime = host.runtime_of(&id);
            if let Some((run_id, generation)) =
                runtime.and_then(|rt| Some((rt.active_run?, rt.process_generation)))
            {
                return Caller {
                    thread_id: id.clone(),
                    run_id,
                    process_generation: generation,
                    kind: goat2_contracts::ThreadKind::User,
                };
            }
            tokio::task::yield_now().await;
        }
    };
    tokio::time::timeout(limit, live)
        .await
        .expect("the run starts")
}

async fn resolve_request(
    host: &Host,
    thread_id: &ThreadId,
    request_id: &str,
    outcome: RequestOutcome,
) {
    host.command(ClientFrame::ResolveRequest {
        machine: None,
        req_id: "r".into(),
        client_request_id: format!("resolve-{request_id}"),
        thread_id: thread_id.clone(),
        request_id: request_id.into(),
        outcome,
        text: None,
        answers: None,
        option_id: None,
    })
    .await
    .unwrap();
}

fn ok_val(result: SurfaceResult) -> Value {
    match result {
        SurfaceResult::Ok { value, .. } => value,
        other => panic!("expected ok, got: {other:?}"),
    }
}

fn err_parts(result: SurfaceResult) -> (ErrorCode, String, String) {
    match result {
        SurfaceResult::Error { error } => (error.code, error.reason, error.message),
        other => panic!("expected error, got: {other:?}"),
    }
}

fn needs_human_id(result: SurfaceResult, expected_path: &str) -> String {
    match result {
        SurfaceResult::NeedsHuman { handoff, next, .. } => {
            assert_eq!(handoff.kind, "approval");
            assert_eq!(handoff.state, "pending");
            assert_eq!(handoff.target_path, expected_path);
            let next = next.expect("next call present");
            assert_eq!(next.after, "approval");
            assert_eq!(next.path, expected_path);
            handoff.handoff_id
        }
        other => panic!("expected needs_human, got: {other:?}"),
    }
}

fn opened_grant_requests(host: &Host, thread_id: &ThreadId) -> Vec<String> {
    host.store()
        .read_after(thread_id, 0)
        .unwrap()
        .into_iter()
        .filter_map(|line| match line.event {
            LogEvent::RequestOpened(opened)
                if opened.kind == RequestKind::Approval
                    && opened.origin == Some(RequestOrigin::Engine)
                    && crate::grants::is_grant_request(&opened.request_id) =>
            {
                Some(opened.request_id.to_string())
            }
            _ => None,
        })
        .collect()
}

async fn invoke_mutation(host: &Host, caller: &Caller, path: &str, key: &str) -> SurfaceResult {
    match path {
        "environment.settings_update" => {
            let mut patch = Map::new();
            patch.insert("computerUseEnabled".to_owned(), json!(false));
            host.mcp()
                .environment_settings_update(
                    caller,
                    EnvironmentSettingsUpdateArgs {
                        patch,
                        client_request_id: key.to_owned(),
                        host: None,
                    },
                )
                .await
        }
        "provider.set_enabled" => {
            host.mcp()
                .provider_set_enabled(
                    caller,
                    ProviderSetEnabledArgs {
                        instance_id: "codex".to_owned(),
                        enabled: true,
                        client_request_id: key.to_owned(),
                        host: None,
                    },
                )
                .await
        }
        "provider.set_default" => {
            host.mcp()
                .provider_set_default(
                    caller,
                    ProviderSetDefaultArgs {
                        instance_id: "codex".to_owned(),
                        model: Some("gpt-6.1-terra".to_owned()),
                        client_request_id: key.to_owned(),
                        host: None,
                    },
                )
                .await
        }
        "provider.use" => {
            let args = ProviderUseArgs {
                driver: "codex".to_owned(),
                instance_id: "codex".to_owned(),
                client_request_id: key.to_owned(),
                host: None,
            };
            host.mcp().provider_use(caller, args).await
        }
        "provider.check" => {
            host.mcp()
                .provider_check(
                    caller,
                    ProviderCheckArgs {
                        instance_id: Some("codex".to_owned()),
                        refresh_models: Some(false),
                        client_request_id: key.to_owned(),
                        host: None,
                    },
                )
                .await
        }
        "machine.connect" => {
            host.mcp()
                .machine_connect(
                    caller,
                    MachineConnectArgs {
                        node_id: "local-dev".to_owned(),
                        name: None,
                        interest: Some("focus".to_owned()),
                        client_request_id: key.to_owned(),
                    },
                )
                .await
        }
        "machine.trust" => {
            host.mcp()
                .machine_trust(
                    caller,
                    MachineTrustArgs {
                        pen_node_id: VALID_PEN_NODE_ID.to_owned(),
                        device_id: "remote-1".to_owned(),
                        client_request_id: key.to_owned(),
                    },
                )
                .await
        }
        "machine.forget" => {
            host.mcp()
                .machine_forget(
                    caller,
                    MachineForgetArgs {
                        node_id: "remote-1".to_owned(),
                        client_request_id: key.to_owned(),
                    },
                )
                .await
        }
        other => panic!("unexpected path: {other}"),
    }
}

fn assert_mutation_ran(path: &str, result: SurfaceResult) {
    match path {
        // Without a live Pen mesh in unit tests, TrustMachine and ForgetMachine pass the gate
        // and execute through WsHost::command, which answers Unavailable / "not_available".
        "machine.trust" | "machine.forget" => {
            let (code, reason, _) = err_parts(result);
            assert_eq!(code, ErrorCode::Unavailable, "{path} should reach command");
            assert_eq!(reason, "not_available", "{path} should reach command");
        }
        _ => {
            let _ = ok_val(result);
        }
    }
}

#[tokio::test]
async fn all_mutations_gate_outside_full_access_and_bypass_inside_full_access() {
    let paths = [
        "environment.settings_update",
        "provider.set_enabled",
        "provider.set_default",
        "provider.use",
        "provider.check",
        "machine.connect",
        "machine.trust",
        "machine.forget",
    ];

    for path in paths {
        let probe = sample_probe(
            None,
            vec![
                sample_model("gpt-legacy", Some(true)),
                sample_model("gpt-6.1-terra", Some(false)),
            ],
        );
        let (host, codex, dir) = make_host(probe).await;
        let cwd = dir.path().display().to_string();

        // 1. Outside full-access: opens inline dock approval request and returns NeedsHuman.
        let (auto_id, auto_caller) =
            start_person_run(&host, &codex, "auto-approve", RuntimeMode::Auto, &cwd).await;
        let req_id = needs_human_id(
            invoke_mutation(&host, &auto_caller, path, "k-1").await,
            path,
        );
        assert!(req_id.starts_with("grant_"), "{path}: {req_id}");
        assert_eq!(opened_grant_requests(&host, &auto_id), vec![req_id.clone()]);

        // Repeating while still pending does not duplicate RequestOpened.
        let req_id_repeat = needs_human_id(
            invoke_mutation(&host, &auto_caller, path, "k-1").await,
            path,
        );
        assert_eq!(req_id_repeat, req_id);
        assert_eq!(opened_grant_requests(&host, &auto_id).len(), 1);

        // Approving the dock request allows the retry to execute.
        resolve_request(&host, &auto_id, &req_id, RequestOutcome::Accept).await;
        assert_mutation_ran(
            path,
            invoke_mutation(&host, &auto_caller, path, "k-1").await,
        );

        // 2. Outside full-access + Decline: returns PermissionDenied / capability_denied.
        let (decline_id, decline_caller) =
            start_person_run(&host, &codex, "auto-decline", RuntimeMode::Auto, &cwd).await;
        let decline_req = needs_human_id(
            invoke_mutation(&host, &decline_caller, path, "k-2").await,
            path,
        );
        resolve_request(&host, &decline_id, &decline_req, RequestOutcome::Decline).await;
        let (code, reason, _) =
            err_parts(invoke_mutation(&host, &decline_caller, path, "k-2").await);
        assert_eq!(code, ErrorCode::PermissionDenied, "{path}");
        assert_eq!(reason, "capability_denied", "{path}");

        // 3. Inside full-access: operational control writes execute directly with zero popup,
        //    while trust-root mutations (machine.trust, machine.forget) ALWAYS require explicit
        //    per-call human confirmation (2026-12-29 owner decision).
        let (full_id, full_caller) =
            start_person_run(&host, &codex, "full", RuntimeMode::FullAccess, &cwd).await;
        if matches!(path, "machine.trust" | "machine.forget") {
            let full_req = needs_human_id(
                invoke_mutation(&host, &full_caller, path, "k-3").await,
                path,
            );
            assert_eq!(
                opened_grant_requests(&host, &full_id),
                vec![full_req.clone()]
            );
            resolve_request(&host, &full_id, &full_req, RequestOutcome::Accept).await;
            assert_mutation_ran(
                path,
                invoke_mutation(&host, &full_caller, path, "k-3").await,
            );
        } else {
            assert_mutation_ran(
                path,
                invoke_mutation(&host, &full_caller, path, "k-3").await,
            );
            assert!(
                opened_grant_requests(&host, &full_id).is_empty(),
                "{path} must not open an approval popup in full-access mode"
            );
        }
    }
}

/// Raises a live thread to `FullAccess` in the middle of its run (the run keeps its id, so a
/// Decline already recorded in it still stands).
async fn raise_to_full_access(host: &Host, thread_id: &ThreadId, key: &str) {
    host.command(ClientFrame::ChangeThread {
        machine: None,
        interaction_mode: None,
        req_id: "r".into(),
        client_request_id: key.into(),
        thread_id: thread_id.clone(),
        model_selection: None,
        runtime_mode: Some(RuntimeMode::FullAccess),
        follow_up_mode: None,
    })
    .await
    .unwrap();
    let start = Instant::now();
    while host
        .store()
        .card(thread_id)
        .is_none_or(|card| card.engine.runtime_mode != RuntimeMode::FullAccess)
    {
        assert!(
            start.elapsed() < Duration::from_secs(30),
            "runtime mode never changed"
        );
        // discipline-allow: test-fixed-sleep bounded poll until the card shows the new runtime mode
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

#[tokio::test]
async fn machine_trust_always_asks_per_binding_even_in_full_access() {
    let probe = sample_probe(None, vec![sample_model("gpt-6.1-terra", Some(false))]);
    let (host, codex, dir) = make_host(probe).await;
    let cwd = dir.path().display().to_string();
    let pen_a = VALID_PEN_NODE_ID;
    let pen_b = "bbbbbbbbbbbbbbbbbbbbbbbbbb";
    let dev_a = "remote-alpha";

    // 1. Even in full-access, machine.trust NEVER bypasses human confirmation: it opens a
    //    per-binding Accept/Decline card and executes only after explicit human approval.
    let (full_id, full_caller) =
        start_person_run(&host, &codex, "full-trust", RuntimeMode::FullAccess, &cwd).await;
    for (pen, key) in [(pen_a, "full-trust-a"), (pen_b, "full-trust-b")] {
        let req_id = needs_human_id(
            host.mcp()
                .machine_trust(
                    &full_caller,
                    MachineTrustArgs {
                        pen_node_id: pen.to_owned(),
                        device_id: dev_a.to_owned(),
                        client_request_id: key.to_owned(),
                    },
                )
                .await,
            "machine.trust",
        );
        resolve_request(&host, &full_id, &req_id, RequestOutcome::Accept).await;
        assert_mutation_ran(
            "machine.trust",
            host.mcp()
                .machine_trust(
                    &full_caller,
                    MachineTrustArgs {
                        pen_node_id: pen.to_owned(),
                        device_id: dev_a.to_owned(),
                        client_request_id: key.to_owned(),
                    },
                )
                .await,
        );
    }
    assert_eq!(
        opened_grant_requests(&host, &full_id).len(),
        2,
        "machine.trust must open one per-binding approval popup per target even in full-access"
    );

    // 2. Outside full-access, machine.trust opens an Accept/Decline-only approval card naming
    //    both penNodeId and deviceId, and does not execute TrustMachine until approved.
    let (ask_id, ask_caller) =
        start_person_run(&host, &codex, "auto-trust", RuntimeMode::Auto, &cwd).await;
    let req_a = needs_human_id(
        host.mcp()
            .machine_trust(
                &ask_caller,
                MachineTrustArgs {
                    pen_node_id: pen_a.to_owned(),
                    device_id: dev_a.to_owned(),
                    client_request_id: "trust-a".to_owned(),
                },
            )
            .await,
        "machine.trust",
    );

    // Inspect the opened RequestOpened event: prompt/reason must name exact penNodeId & deviceId,
    // and options must contain ONLY Accept and Decline (no AcceptForSession).
    let opened = host
        .store()
        .read_after(&ask_id, 0)
        .unwrap()
        .into_iter()
        .find_map(|line| match line.event {
            LogEvent::RequestOpened(opened) if opened.request_id.as_str() == req_a => Some(opened),
            _ => None,
        })
        .expect("trust RequestOpened present");
    let context = opened.context.as_deref().unwrap_or("");
    assert!(
        context.contains(pen_a),
        "context missing penNodeId: {context}"
    );
    assert!(
        context.contains(dev_a),
        "context missing deviceId: {context}"
    );
    let item = opened.item.expect("approval item present");
    match item.body {
        goat2_contracts::TurnItemBody::ApprovalRequest { options, .. } => {
            let decisions: Vec<_> = options
                .expect("options present")
                .into_iter()
                .map(|o| o.decision)
                .collect();
            assert_eq!(
                decisions,
                vec![
                    goat2_contracts::ApprovalDecision::Accept,
                    goat2_contracts::ApprovalDecision::Decline,
                ]
            );
        }
        other => panic!("expected ApprovalRequest item, got {other:?}"),
    }

    // Approving (pen_a, dev_a) allows that exact binding to reach TrustMachine...
    resolve_request(&host, &ask_id, &req_a, RequestOutcome::Accept).await;
    assert_mutation_ran(
        "machine.trust",
        host.mcp()
            .machine_trust(
                &ask_caller,
                MachineTrustArgs {
                    pen_node_id: pen_a.to_owned(),
                    device_id: dev_a.to_owned(),
                    client_request_id: "trust-a".to_owned(),
                },
            )
            .await,
    );

    // ...while a different Pen node id for the same device still requires its own approval!
    let req_b = needs_human_id(
        host.mcp()
            .machine_trust(
                &ask_caller,
                MachineTrustArgs {
                    pen_node_id: pen_b.to_owned(),
                    device_id: dev_a.to_owned(),
                    client_request_id: "trust-b".to_owned(),
                },
            )
            .await,
        "machine.trust",
    );
    assert_ne!(req_a, req_b);

    // 3. A Decline recorded in this run still stands after the thread is raised to full-access
    //    mid-run: the declined binding stays refused (even with a fresh clientRequestId), while a
    //    different binding still requires its own explicit per-binding confirmation card and
    //    another operational tool runs directly.
    resolve_request(&host, &ask_id, &req_b, RequestOutcome::Decline).await;
    raise_to_full_access(&host, &ask_id, "raise-trust").await;
    let (code, reason, _) = err_parts(
        host.mcp()
            .machine_trust(
                &ask_caller,
                MachineTrustArgs {
                    pen_node_id: pen_b.to_owned(),
                    device_id: dev_a.to_owned(),
                    client_request_id: "trust-b-retry".to_owned(),
                },
            )
            .await,
    );
    assert_eq!(code, ErrorCode::PermissionDenied);
    assert_eq!(reason, "capability_denied");
    let req_c = needs_human_id(
        host.mcp()
            .machine_trust(
                &ask_caller,
                MachineTrustArgs {
                    pen_node_id: pen_a.to_owned(),
                    device_id: "remote-beta".to_owned(),
                    client_request_id: "trust-c".to_owned(),
                },
            )
            .await,
        "machine.trust",
    );
    assert_ne!(req_c, req_b);
    super::gate::authorize_control_write(&host, &ask_caller, "bot.create", Some("after-trust"))
        .await
        .expect("another tool still runs directly in full-access");

    // 4. Outside full-access, "Always allow" (AcceptForSession) on settings.write MUST NOT
    //    authorize machine.trust or machine.forget.
    let (auto_id, auto_caller) =
        start_person_run(&host, &codex, "auto-session", RuntimeMode::Auto, &cwd).await;
    let settings_req = needs_human_id(
        invoke_mutation(&host, &auto_caller, "environment.settings_update", "s-1").await,
        "environment.settings_update",
    );
    resolve_request(
        &host,
        &auto_id,
        &settings_req,
        RequestOutcome::AcceptForSession,
    )
    .await;
    assert_mutation_ran(
        "environment.settings_update",
        invoke_mutation(&host, &auto_caller, "environment.settings_update", "s-1").await,
    );

    // Both machine.forget and machine.trust still return NeedsHuman with distinct grant requests!
    let forget_req = needs_human_id(
        invoke_mutation(&host, &auto_caller, "machine.forget", "f-1").await,
        "machine.forget",
    );
    let trust_req = needs_human_id(
        invoke_mutation(&host, &auto_caller, "machine.trust", "t-1").await,
        "machine.trust",
    );
    assert_ne!(forget_req, settings_req);
    assert_ne!(trust_req, settings_req);
    assert_ne!(trust_req, forget_req);
}

#[tokio::test]
async fn bot_write_runs_directly_in_full_access_and_asks_per_call_outside_it() {
    let probe = sample_probe(None, vec![sample_model("gpt-6.1-terra", Some(false))]);
    let (host, codex, dir) = make_host(probe).await;
    let cwd = dir.path().display().to_string();

    let (full_id, full_caller) = start_person_run(
        &host,
        &codex,
        "full-bot-write",
        RuntimeMode::FullAccess,
        &cwd,
    )
    .await;

    // 1. Missing or malformed targets for bot.create / bot.update fail closed with InvalidRequest
    //    without opening any approval card.
    for (path, bad_target) in [
        ("bot.create", None),
        ("bot.create", Some("")),
        ("bot.create", Some("   ")),
        ("bot.update", None),
        ("bot.update", Some("goat")),
        ("bot.update", Some(":digest-a")),
        ("bot.update", Some("goat:")),
        ("bot.update", Some("  :  ")),
    ] {
        let err = super::gate::authorize_control_write(&host, &full_caller, path, bad_target)
            .await
            .expect_err("invalid target must be rejected");
        let (code, reason, _) = err_parts(err);
        assert_eq!(code, ErrorCode::InvalidRequest, "{path} {bad_target:?}");
        assert_eq!(reason, "invalid_request", "{path} {bad_target:?}");
    }
    assert!(
        opened_grant_requests(&host, &full_id).is_empty(),
        "invalid bot.write targets must not open approval requests"
    );

    let inspect_opened = |thread_id: &ThreadId, req_id: &str| {
        let opened = host
            .store()
            .read_after(thread_id, 0)
            .unwrap()
            .into_iter()
            .find_map(|line| match line.event {
                LogEvent::RequestOpened(opened) if opened.request_id.as_str() == req_id => {
                    Some(opened)
                }
                _ => None,
            })
            .expect("RequestOpened present");
        let item = opened.item.clone().expect("approval item present");
        let decisions: Vec<_> = match item.body {
            goat2_contracts::TurnItemBody::ApprovalRequest { options, .. } => options
                .expect("options present")
                .into_iter()
                .map(|o| o.decision)
                .collect(),
            other => panic!("expected ApprovalRequest item, got {other:?}"),
        };
        assert_eq!(
            decisions,
            vec![
                goat2_contracts::ApprovalDecision::Accept,
                goat2_contracts::ApprovalDecision::Decline,
            ],
            "bot.write must only offer Accept and Decline (never AcceptForSession)"
        );
        opened
    };

    // 2. In FullAccess, bot.create and bot.update (Main Bot included) pass the gate directly with
    //    no approval card.
    for (path, target) in [
        ("bot.create", "create-digest-a"),
        ("bot.create", "create-digest-b"),
        ("bot.update", "bot_member:digest-a"),
        ("bot.update", "goat:digest-a"),
    ] {
        super::gate::authorize_control_write(&host, &full_caller, path, Some(target))
            .await
            .unwrap_or_else(|err| panic!("{path} {target} must pass in full-access: {err:?}"));
    }
    assert!(
        opened_grant_requests(&host, &full_id).is_empty(),
        "bot.write must not open an approval popup in full-access mode"
    );

    // 3. Outside FullAccess, bot.create requires explicit Accept/Decline approval scoped to the
    //    single call digest.
    let (ask_id, ask_caller) =
        start_person_run(&host, &codex, "ask-bot-write", RuntimeMode::Auto, &cwd).await;
    let create_req_a = needs_human_id(
        super::gate::authorize_control_write(
            &host,
            &ask_caller,
            "bot.create",
            Some("create-digest-a"),
        )
        .await
        .unwrap_err(),
        "bot.create",
    );
    let _ = inspect_opened(&ask_id, &create_req_a);

    resolve_request(&host, &ask_id, &create_req_a, RequestOutcome::Accept).await;
    super::gate::authorize_control_write(&host, &ask_caller, "bot.create", Some("create-digest-a"))
        .await
        .expect("approved bot.create target A should pass");

    // A different bot.create target in the same run still requires its own approval.
    let create_req_b = needs_human_id(
        super::gate::authorize_control_write(
            &host,
            &ask_caller,
            "bot.create",
            Some("create-digest-b"),
        )
        .await
        .unwrap_err(),
        "bot.create",
    );
    assert_ne!(create_req_a, create_req_b);

    // 4. Outside FullAccess, bot.update requires explicit Accept/Decline approval naming botId,
    //    and approving target A NEVER authorizes a different bot (e.g. Main Bot) or different patch.
    let update_member_a = needs_human_id(
        super::gate::authorize_control_write(
            &host,
            &ask_caller,
            "bot.update",
            Some("bot_member:digest-a"),
        )
        .await
        .unwrap_err(),
        "bot.update",
    );
    let opened_member = inspect_opened(&ask_id, &update_member_a);
    assert!(
        opened_member
            .context
            .as_deref()
            .unwrap_or("")
            .contains("bot_member"),
        "bot.update prompt must name target botId: {:?}",
        opened_member.context
    );

    resolve_request(&host, &ask_id, &update_member_a, RequestOutcome::Accept).await;
    super::gate::authorize_control_write(
        &host,
        &ask_caller,
        "bot.update",
        Some("bot_member:digest-a"),
    )
    .await
    .expect("approved bot.update target A should pass");

    // Same bot, different patch digest -> still gated.
    let update_member_b = needs_human_id(
        super::gate::authorize_control_write(
            &host,
            &ask_caller,
            "bot.update",
            Some("bot_member:digest-b"),
        )
        .await
        .unwrap_err(),
        "bot.update",
    );
    assert_ne!(update_member_a, update_member_b);

    // Main Bot ('goat') -> still gated, prompt names 'goat', and Decline blocks the call.
    let update_main = needs_human_id(
        super::gate::authorize_control_write(
            &host,
            &ask_caller,
            "bot.update",
            Some("goat:digest-a"),
        )
        .await
        .unwrap_err(),
        "bot.update",
    );
    assert_ne!(update_member_a, update_main);
    let opened_main = inspect_opened(&ask_id, &update_main);
    assert!(
        opened_main
            .context
            .as_deref()
            .unwrap_or("")
            .contains("goat"),
        "Main Bot update prompt must name 'goat': {:?}",
        opened_main.context
    );
    resolve_request(&host, &ask_id, &update_main, RequestOutcome::Decline).await;
    let (code, reason, _) = err_parts(
        super::gate::authorize_control_write(
            &host,
            &ask_caller,
            "bot.update",
            Some("goat:digest-a"),
        )
        .await
        .unwrap_err(),
    );
    assert_eq!(code, ErrorCode::PermissionDenied);
    assert_eq!(reason, "capability_denied");

    // 5. That Decline still stands after the run is raised to FullAccess mid-run, for any later
    //    bot.update in the run (another patch or clientRequestId included), while bot.create
    //    passes directly.
    raise_to_full_access(&host, &ask_id, "raise-bot-write").await;
    let (code, reason, _) = err_parts(
        super::gate::authorize_control_write(
            &host,
            &ask_caller,
            "bot.update",
            Some("goat:digest-a"),
        )
        .await
        .unwrap_err(),
    );
    assert_eq!(code, ErrorCode::PermissionDenied);
    assert_eq!(reason, "capability_denied");
    let (code, reason, _) = err_parts(
        super::gate::authorize_control_write(
            &host,
            &ask_caller,
            "bot.update",
            Some("bot_member:digest-c"),
        )
        .await
        .unwrap_err(),
    );
    assert_eq!(code, ErrorCode::PermissionDenied);
    assert_eq!(reason, "capability_denied");
    super::gate::authorize_control_write(&host, &ask_caller, "bot.create", Some("create-digest-c"))
        .await
        .expect("bot.create passes once the run is in full-access");

    // 6. Outside full-access, settings.write "Always allow" (AcceptForSession) NEVER authorizes
    //    bot.create or bot.update, while it does authorize settings.write paths like skill.set_enabled.
    let (auto_id, auto_caller) =
        start_person_run(&host, &codex, "auto-bot-write", RuntimeMode::Auto, &cwd).await;
    let settings_req = needs_human_id(
        invoke_mutation(&host, &auto_caller, "environment.settings_update", "sw-1").await,
        "environment.settings_update",
    );
    resolve_request(
        &host,
        &auto_id,
        &settings_req,
        RequestOutcome::AcceptForSession,
    )
    .await;
    assert_mutation_ran(
        "environment.settings_update",
        invoke_mutation(&host, &auto_caller, "environment.settings_update", "sw-1").await,
    );
    super::gate::authorize_control_write(&host, &auto_caller, "skill.set_enabled", None)
        .await
        .expect("settings.write AcceptForSession should authorize skill.set_enabled");

    let auto_create_req = needs_human_id(
        super::gate::authorize_control_write(
            &host,
            &auto_caller,
            "bot.create",
            Some("auto-create-1"),
        )
        .await
        .unwrap_err(),
        "bot.create",
    );
    let auto_update_req = needs_human_id(
        super::gate::authorize_control_write(
            &host,
            &auto_caller,
            "bot.update",
            Some("goat:auto-update-1"),
        )
        .await
        .unwrap_err(),
        "bot.update",
    );
    assert_ne!(auto_create_req, settings_req);
    assert_ne!(auto_update_req, settings_req);
    assert_ne!(auto_create_req, auto_update_req);
    let _ = inspect_opened(&auto_id, &auto_create_req);
    let _ = inspect_opened(&auto_id, &auto_update_req);
}

/// Full-access boundary for the control gate: operational paths run directly, while the two
/// irreversible deletions stay with the person in every mode.
#[tokio::test]
async fn full_access_runs_operational_gates_directly_and_keeps_irreversible_deletes_gated() {
    let probe = sample_probe(None, vec![sample_model("gpt-6.1-terra", Some(false))]);
    let (host, codex, dir) = make_host(probe).await;
    let cwd = dir.path().display().to_string();
    let aside = Some("aside:node-b:codex-2");
    let clean = format!("{}|2 GOAT caches", "a".repeat(64));
    let decommission = Some("remote-alpha|uninstall");

    // 1. Full-access: provider.login with the Aside handoff passes without a card...
    let (full_id, full_caller) =
        start_person_run(&host, &codex, "full-gates", RuntimeMode::FullAccess, &cwd).await;
    super::gate::authorize_control_write(&host, &full_caller, "provider.login", aside)
        .await
        .expect("full-access provider.login (aside) runs directly");
    assert!(opened_grant_requests(&host, &full_id).is_empty());

    // ...while storage.clean and machine.decommission still ask the person.
    for (path, target) in [
        ("storage.clean", Some(clean.as_str())),
        ("machine.decommission", decommission),
    ] {
        let id = needs_human_id(
            super::gate::authorize_control_write(&host, &full_caller, path, target)
                .await
                .expect_err("irreversible deletes stay gated in full-access"),
            path,
        );
        assert!(id.starts_with("grant_"), "{path}: {id}");
    }
    assert_eq!(opened_grant_requests(&host, &full_id).len(), 2);

    // 2. Outside full-access, provider.login (aside) asks with Accept/Decline only.
    let (auto_id, auto_caller) =
        start_person_run(&host, &codex, "auto-gates", RuntimeMode::Auto, &cwd).await;
    let aside_req = needs_human_id(
        super::gate::authorize_control_write(&host, &auto_caller, "provider.login", aside)
            .await
            .expect_err("provider.login (aside) asks outside full-access"),
        "provider.login",
    );
    assert_eq!(opened_grant_requests(&host, &auto_id), vec![aside_req]);
}

#[tokio::test]
async fn settings_allowlist_refusals_never_echo_secrets_and_full_access_update_persists() {
    let (host, codex, dir) = make_host(sample_probe(
        None,
        vec![sample_model("gpt-6.1-terra", Some(false))],
    ))
    .await;
    let cwd = dir.path().display().to_string();
    let (_full_id, full_caller) = start_person_run(
        &host,
        &codex,
        "full-settings",
        RuntimeMode::FullAccess,
        &cwd,
    )
    .await;

    let secret_payload = "super-secret-value-never-echo-987654321";

    // All 4 person-only keys are refused with PermissionDenied / setting_not_allowed.
    for key in [
        "mcpServers",
        "goatBotAlerts",
        "keepAwakeWhileAgentsWork",
        "enableAgentThemeWrites",
    ] {
        let mut patch = Map::new();
        patch.insert(
            key.to_owned(),
            json!({ "token": secret_payload, "nested": SAMPLE_TOKEN }),
        );
        let (code, reason, message) = err_parts(
            host.mcp()
                .environment_settings_update(
                    &full_caller,
                    EnvironmentSettingsUpdateArgs {
                        patch,
                        client_request_id: format!("deny-{key}"),
                        host: None,
                    },
                )
                .await,
        );
        assert_eq!(code, ErrorCode::PermissionDenied, "{key}");
        assert_eq!(reason, "setting_not_allowed", "{key}");
        assert!(!message.contains(secret_payload), "{key}: leaked payload");
        assert!(!message.contains(SAMPLE_TOKEN), "{key}: leaked token");
    }

    // Unknown key is refused with InvalidRequest / setting_not_allowed without echoing value.
    let mut unknown_patch = Map::new();
    unknown_patch.insert("nonExistentKey".to_owned(), json!(secret_payload));
    let (code, reason, message) = err_parts(
        host.mcp()
            .environment_settings_update(
                &full_caller,
                EnvironmentSettingsUpdateArgs {
                    patch: unknown_patch,
                    client_request_id: "deny-unknown".to_owned(),
                    host: None,
                },
            )
            .await,
    );
    assert_eq!(code, ErrorCode::InvalidRequest);
    assert_eq!(reason, "setting_not_allowed");
    assert!(!message.contains(secret_payload));

    // Invalid value type is refused with InvalidRequest / invalid_setting_value without echoing value.
    let mut bad_type = Map::new();
    bad_type.insert("computerUseEnabled".to_owned(), json!(secret_payload));
    let (code, reason, message) = err_parts(
        host.mcp()
            .environment_settings_update(
                &full_caller,
                EnvironmentSettingsUpdateArgs {
                    patch: bad_type,
                    client_request_id: "bad-type".to_owned(),
                    host: None,
                },
            )
            .await,
    );
    assert_eq!(code, ErrorCode::InvalidRequest);
    assert_eq!(reason, "invalid_setting_value");
    assert!(!message.contains(secret_payload));

    // Empty patch is refused with InvalidRequest / empty_patch.
    let (code, reason, _) = err_parts(
        host.mcp()
            .environment_settings_update(
                &full_caller,
                EnvironmentSettingsUpdateArgs {
                    patch: Map::new(),
                    client_request_id: "empty".to_owned(),
                    host: None,
                },
            )
            .await,
    );
    assert_eq!(code, ErrorCode::InvalidRequest);
    assert_eq!(reason, "empty_patch");

    // Valid update inside full-access updates HostSettings.computer_use_enabled to false and reads back.
    assert!(host.settings_store().get().computer_use_enabled);
    let mut ok_patch = Map::new();
    ok_patch.insert("computerUseEnabled".to_owned(), json!(false));
    let updated = ok_val(
        host.mcp()
            .environment_settings_update(
                &full_caller,
                EnvironmentSettingsUpdateArgs {
                    patch: ok_patch,
                    client_request_id: "cua-off".to_owned(),
                    host: None,
                },
            )
            .await,
    );
    assert_eq!(updated["updated"], json!(["computerUseEnabled"]));
    assert!(!host.settings_store().get().computer_use_enabled);

    // #4146: an agent never turns computer use on (a person does), and never touches remote live
    // access (person-only); both are refused before anything changes.
    for (key, value, code, reason) in [
        (
            "computerUseEnabled",
            json!(true),
            ErrorCode::PermissionDenied,
            "setting_person_only_enable",
        ),
        (
            "remoteLiveAccess",
            json!({"desktop": "control"}),
            ErrorCode::PermissionDenied,
            "setting_not_allowed",
        ),
    ] {
        let mut patch = Map::new();
        patch.insert(key.to_owned(), value);
        let (got_code, got_reason, _) = err_parts(
            host.mcp()
                .environment_settings_update(
                    &full_caller,
                    EnvironmentSettingsUpdateArgs {
                        patch,
                        client_request_id: format!("refused-{key}"),
                        host: None,
                    },
                )
                .await,
        );
        assert_eq!((got_code, got_reason.as_str()), (code, reason), "{key}");
    }
    assert!(!host.settings_store().get().computer_use_enabled);
    assert_eq!(
        host.settings_store().get().remote_live_access,
        goat2_contracts::RemoteLiveAccess::default()
    );

    let read_back = ok_val(
        host.mcp()
            .environment_settings_read(
                &full_caller,
                EnvironmentSettingsReadArgs {
                    keys: Some(vec!["computerUseEnabled".to_owned()]),
                    host: None,
                },
            )
            .await,
    );
    assert_eq!(
        read_back["settings"],
        json!([{
            "key": "computerUseEnabled",
            "access": "agent",
            "value": false,
        }])
    );
}

#[tokio::test]
async fn settings_read_and_machine_status_redact_secrets_without_prompt_outside_full_access() {
    let (host, codex, dir) = make_host(sample_probe(
        None,
        vec![sample_model("gpt-6.1-terra", Some(false))],
    ))
    .await;
    let cwd = dir.path().display().to_string();

    // Seed a token pattern into threadTitleInstructions and register a live approval secret.
    let live_secret = "live-secret-approval-value-xyz789";
    let _reg = host
        .secrets_state()
        .approval_values()
        .register(live_secret)
        .unwrap();
    host.settings_store()
        .update(|s| {
            s.thread_title_instructions =
                format!("Use Bearer {SAMPLE_TOKEN} and {live_secret} when naming threads");
        })
        .unwrap();

    let (auto_id, auto_caller) =
        start_person_run(&host, &codex, "auto-reads", RuntimeMode::Auto, &cwd).await;

    // 1. environment.settings_read works directly without approval popup.
    let read = ok_val(
        host.mcp()
            .environment_settings_read(
                &auto_caller,
                EnvironmentSettingsReadArgs {
                    keys: Some(vec![
                        "mcpServers".to_owned(),
                        "threadTitleInstructions".to_owned(),
                    ]),
                    host: None,
                },
            )
            .await,
    );
    let rows = read["settings"].as_array().unwrap();
    assert_eq!(rows.len(), 2);

    // Person-only mcpServers omits value and includes reason.
    assert_eq!(rows[0]["key"], "mcpServers");
    assert_eq!(rows[0]["access"], "person");
    assert!(rows[0].get("value").is_none());
    assert!(rows[0]["reason"].as_str().is_some_and(|r| !r.is_empty()));

    // Agent-writable threadTitleInstructions is redacted of both token pattern and live secret.
    assert_eq!(rows[1]["key"], "threadTitleInstructions");
    assert_eq!(rows[1]["access"], "agent");
    let instructions = rows[1]["value"].as_str().unwrap();
    assert!(!instructions.contains(SAMPLE_TOKEN), "{instructions}");
    assert!(!instructions.contains(live_secret), "{instructions}");
    assert!(instructions.contains("[REDACTED]"), "{instructions}");

    // 2. machine.status works directly without approval popup outside full-access.
    let status = ok_val(
        host.mcp()
            .machine_status(&auto_caller, MachineStatusArgs { node_id: None })
            .await,
    );
    assert_eq!(status["thisMachine"]["nodeId"], "local-dev");
    assert_eq!(status["machines"].as_array().unwrap().len(), 1);
    assert_eq!(
        status["machines"][0]["status"]["machine"]["nodeId"],
        "local-dev"
    );

    // Filtering by an absent node_id returns NotFound / machine_not_found.
    let (code, reason, _) = err_parts(
        host.mcp()
            .machine_status(
                &auto_caller,
                MachineStatusArgs {
                    node_id: Some("missing-node".to_owned()),
                },
            )
            .await,
    );
    assert_eq!(code, ErrorCode::NotFound);
    assert_eq!(reason, "machine_not_found");

    // Neither read opened any approval request.
    assert!(opened_grant_requests(&host, &auto_id).is_empty());
}

#[tokio::test]
async fn provider_and_machine_handlers_behaviour_and_validation() {
    let probe = sample_probe(
        Some(&format!(
            "Checked with Authorization: Bearer {SAMPLE_TOKEN}"
        )),
        vec![
            sample_model("legacy-v1", Some(true)),
            sample_model("current-v2", Some(false)),
        ],
    );
    let (host, codex, dir) = make_host(probe).await;
    let cwd = dir.path().display().to_string();
    let (_id, caller) =
        start_person_run(&host, &codex, "full-ops", RuntimeMode::FullAccess, &cwd).await;

    // provider.set_enabled toggles enabled off and back on, and rejects invalid/missing ids.
    let (code, reason, _) = err_parts(
        host.mcp()
            .provider_set_enabled(
                &caller,
                ProviderSetEnabledArgs {
                    instance_id: "1bad!".to_owned(),
                    enabled: false,
                    client_request_id: "p-bad".to_owned(),
                    host: None,
                },
            )
            .await,
    );
    assert_eq!(code, ErrorCode::InvalidRequest);
    assert_eq!(reason, "invalid_instance_id");

    let (code, reason, _) = err_parts(
        host.mcp()
            .provider_set_enabled(
                &caller,
                ProviderSetEnabledArgs {
                    instance_id: "does-not-exist".to_owned(),
                    enabled: false,
                    client_request_id: "p-missing".to_owned(),
                    host: None,
                },
            )
            .await,
    );
    assert_eq!(code, ErrorCode::NotFound);
    assert_eq!(reason, "provider_not_found");

    let disabled = ok_val(
        host.mcp()
            .provider_set_enabled(
                &caller,
                ProviderSetEnabledArgs {
                    instance_id: "codex".to_owned(),
                    enabled: false,
                    client_request_id: "p-off".to_owned(),
                    host: None,
                },
            )
            .await,
    );
    assert_eq!(disabled["enabled"], false);
    assert!(
        !host
            .provider_registry()
            .current()
            .unwrap()
            .iter()
            .find(|p| p.instance_id.as_str() == "codex")
            .unwrap()
            .enabled
    );

    // provider.set_default omits model -> picks first non-legacy ("current-v2") and re-enables codex.
    let set_def = ok_val(
        host.mcp()
            .provider_set_default(
                &caller,
                ProviderSetDefaultArgs {
                    instance_id: "codex".to_owned(),
                    model: None,
                    client_request_id: "p-def".to_owned(),
                    host: None,
                },
            )
            .await,
    );
    assert_eq!(set_def["instanceId"], "codex");
    assert_eq!(set_def["model"], "current-v2");
    assert_eq!(
        host.settings_store()
            .get()
            .text_generation_model_selection
            .model,
        "current-v2"
    );
    assert!(
        host.provider_registry()
            .current()
            .unwrap()
            .iter()
            .find(|p| p.instance_id.as_str() == "codex")
            .unwrap()
            .enabled
    );

    // provider.check returns redacted probe message.
    let checked = ok_val(
        host.mcp()
            .provider_check(
                &caller,
                ProviderCheckArgs {
                    instance_id: Some("codex".to_owned()),
                    refresh_models: Some(true),
                    client_request_id: "p-check".to_owned(),
                    host: None,
                },
            )
            .await,
    );
    let msg = checked["providers"][0]["message"].as_str().unwrap();
    assert!(!msg.contains(SAMPLE_TOKEN), "{msg}");
    assert!(msg.contains("[REDACTED]"), "{msg}");

    // machine.connect on local machine succeeds with interest; invalid interest / remote rejected.
    let connected = ok_val(
        host.mcp()
            .machine_connect(
                &caller,
                MachineConnectArgs {
                    node_id: "local-dev".to_owned(),
                    name: None,
                    interest: Some("visible".to_owned()),
                    client_request_id: "m-local".to_owned(),
                },
            )
            .await,
    );
    assert_eq!(connected["connected"], true);
    assert_eq!(connected["machine"]["name"], "Local Dev");
    assert_eq!(connected["interest"], "visible");

    let (code, reason, _) = err_parts(
        host.mcp()
            .machine_connect(
                &caller,
                MachineConnectArgs {
                    node_id: "local-dev".to_owned(),
                    name: None,
                    interest: Some("bogus".to_owned()),
                    client_request_id: "m-bad-int".to_owned(),
                },
            )
            .await,
    );
    assert_eq!(code, ErrorCode::InvalidRequest);
    assert_eq!(reason, "invalid_interest");

    let (code, reason, _) = err_parts(
        host.mcp()
            .machine_connect(
                &caller,
                MachineConnectArgs {
                    node_id: "remote-box".to_owned(),
                    name: None,
                    interest: None,
                    client_request_id: "m-remote".to_owned(),
                },
            )
            .await,
    );
    assert_eq!(code, ErrorCode::Unavailable);
    assert_eq!(reason, "not_available");

    // machine.trust and machine.forget validate inputs strictly.
    let (code, reason, _) = err_parts(
        host.mcp()
            .machine_trust(
                &caller,
                MachineTrustArgs {
                    pen_node_id: "too-short".to_owned(),
                    device_id: "remote-1".to_owned(),
                    client_request_id: "m-trust-bad".to_owned(),
                },
            )
            .await,
    );
    assert_eq!(code, ErrorCode::InvalidRequest);
    assert_eq!(reason, "invalid_pen_node_id");

    let (code, reason, _) = err_parts(
        host.mcp()
            .machine_trust(
                &caller,
                MachineTrustArgs {
                    pen_node_id: VALID_PEN_NODE_ID.to_owned(),
                    device_id: "-invalid-start".to_owned(),
                    client_request_id: "m-trust-bad-dev".to_owned(),
                },
            )
            .await,
    );
    assert_eq!(code, ErrorCode::InvalidRequest);
    assert_eq!(reason, "invalid_device_id");

    let (code, reason, _) = err_parts(
        host.mcp()
            .machine_forget(
                &caller,
                MachineForgetArgs {
                    node_id: "-bad-node".to_owned(),
                    client_request_id: "m-forget-bad".to_owned(),
                },
            )
            .await,
    );
    assert_eq!(code, ErrorCode::InvalidRequest);
    assert_eq!(reason, "invalid_node_id");
}

#[test]
fn validators_cli_parser_and_redact_value_unit_checks() {
    use super::{machine, provider, redact_value, settings};

    // redact_value replaces longest secrets first and runs shared pattern redaction.
    let mut val = json!({
        "nested": [
            "prefix secret-longer-token and secret and Bearer sk-ant-api03-abcdef1234567890"
        ],
        "flag": true,
        "count": 42
    });
    redact_value(
        &mut val,
        &["secret".to_owned(), "secret-longer-token".to_owned()],
    );
    let text = val["nested"][0].as_str().unwrap();
    assert!(!text.contains("secret-longer-token"), "{text}");
    assert!(!text.contains("-longer-token"), "{text}");
    assert!(!text.contains("secret"), "{text}");
    assert!(!text.contains("sk-ant-api03-abcdef1234567890"), "{text}");
    assert!(text.contains("prefix [REDACTED] and [REDACTED]"), "{text}");

    // Settings key predicates & CLI parser.
    assert!(settings::is_known_key("computerUseEnabled"));
    assert!(settings::is_agent_writable("computerUseEnabled"));
    assert!(settings::is_known_key("mcpServers"));
    assert!(!settings::is_agent_writable("mcpServers"));
    assert!(!settings::is_known_key("unknownKey"));

    assert_eq!(
        settings::parse_cli_value("computerUseEnabled", "off").unwrap(),
        json!(false)
    );
    // #4146: agents turn computer use off, never on.
    assert_eq!(
        settings::parse_cli_value("computerUseEnabled", "1")
            .unwrap_err()
            .reason,
        "setting_person_only_enable"
    );
    assert_eq!(
        settings::parse_cli_value("agentToolListing", "full").unwrap(),
        json!("full")
    );
    assert_eq!(
        settings::parse_cli_value("worktreeCleanup", "null").unwrap(),
        Value::Null
    );
    assert_eq!(
        settings::parse_cli_value("disabledGlobalSkills", r#"["goat:foo"]"#).unwrap(),
        json!(["goat:foo"])
    );
    assert_eq!(
        settings::parse_cli_value("mcpServers", "{}")
            .unwrap_err()
            .code,
        ErrorCode::PermissionDenied
    );

    // Provider & machine validators.
    assert!(provider::validate_instance_id("codex"));
    assert!(provider::validate_instance_id("claude_work-1"));
    assert!(!provider::validate_instance_id(""));
    assert!(!provider::validate_instance_id("1codex"));
    assert!(!provider::validate_instance_id("codex.1"));

    assert!(machine::validate_device_id("mac-studio.1_a"));
    assert!(!machine::validate_device_id(""));
    assert!(!machine::validate_device_id(".bad"));

    assert!(machine::validate_pen_node_id(VALID_PEN_NODE_ID));
    assert!(machine::validate_pen_node_id("a234567bcdefghijklmnopqrst"));
    assert!(!machine::validate_pen_node_id("a0189bcdefghijklmnopqrstuv"));
    assert!(!machine::validate_pen_node_id("short"));

    assert_eq!(
        machine::parse_interest("focus"),
        Some(MachineInterest::Focus)
    );
    assert_eq!(
        machine::parse_interest("visible"),
        Some(MachineInterest::Visible)
    );
    assert_eq!(
        machine::parse_interest("summary"),
        Some(MachineInterest::Summary)
    );
    assert_eq!(machine::parse_interest("other"), None);
}

#[test]
fn machine_drain_registry_enforces_transitions_persistence_and_placement_admission() {
    use super::machine::{DrainRegistryError, MachineDrainRegistry};
    use goat2_fleet::admission::{
        AdmitContext, AdmitDecision, DrainState, DrainTransitionError, FencedRefusal, PlacementKey,
    };

    let dir = tempfile::tempdir().unwrap();
    let reg = MachineDrainRegistry::load(dir.path());
    assert_eq!(reg.state("node-1"), DrainState::Active);

    // Invalid node id fails closed across every mutator.
    assert_eq!(reg.cordon("-bad"), Err(DrainRegistryError::InvalidNodeId));
    assert_eq!(reg.uncordon(""), Err(DrainRegistryError::InvalidNodeId));
    assert_eq!(
        reg.begin_drain(".bad", 0),
        Err(DrainRegistryError::InvalidNodeId)
    );
    assert_eq!(
        reg.complete_drain(".bad", 0),
        Err(DrainRegistryError::InvalidNodeId)
    );

    // Completing drain before entering Draining fails closed.
    assert_eq!(
        reg.complete_drain("node-1", 0),
        Err(DrainRegistryError::Transition(
            DrainTransitionError::NotDraining
        ))
    );

    // Active -> Cordoned -> persists across reload.
    assert_eq!(reg.cordon("node-1"), Ok(DrainState::Cordoned));
    assert_eq!(reg.state("node-1"), DrainState::Cordoned);
    assert_eq!(
        MachineDrainRegistry::load(dir.path()).state("node-1"),
        DrainState::Cordoned
    );

    // Cordoned -> Draining (with 2 active runs) -> cannot complete until runs reach 0.
    assert_eq!(reg.begin_drain("node-1", 2), Ok(DrainState::Draining));
    assert_eq!(
        reg.complete_drain("node-1", 2),
        Err(DrainRegistryError::Transition(
            DrainTransitionError::ActiveRunsRemaining { active_runs: 2 }
        ))
    );
    assert_eq!(reg.complete_drain("node-1", 0), Ok(DrainState::Drained));
    assert_eq!(
        reg.complete_drain("node-1", 0),
        Err(DrainRegistryError::Transition(
            DrainTransitionError::AlreadyDrained
        ))
    );

    // Placement admission fences new keys while Drained, admits after uncordon.
    let key = PlacementKey {
        owner_key: "goal:1".to_owned(),
        attempt: 1,
        issued_at_ms: 1_790_000_000_000,
        fence: 1,
    };
    let ctx = AdmitContext {
        now_ms: 1_790_000_000_000,
        watermark_ms: 0,
        placer_rows: 0,
        cordoned: false,
        pending: 0,
        live: 0,
        max_threads: None,
    };
    match reg.admit_placement("node-1", None, key.clone(), "placer-a", "d1", &ctx) {
        AdmitDecision::RefusedFenced(row) => {
            assert_eq!(row.refused, Some(FencedRefusal::Cordoned));
        }
        other => panic!("expected RefusedFenced(Cordoned), got {other:?}"),
    }

    assert_eq!(reg.uncordon("node-1"), Ok(DrainState::Active));
    assert_eq!(
        MachineDrainRegistry::load(dir.path()).state("node-1"),
        DrainState::Active
    );
    assert!(matches!(
        reg.admit_placement("node-1", None, key, "placer-a", "d1", &ctx),
        AdmitDecision::Admitted(_)
    ));
}

#[tokio::test]
async fn host_cordon_drain_projects_to_machine_status_host_status_and_placement_admission() {
    use super::machine::{
        admit_placement_for_host, complete_drain_machine, cordon_machine, drain_machine,
        machine_drain_state, select_placement_target, uncordon_machine,
    };
    use crate::api::{HostStatusArgs, HostStatusPlacementArgs};
    use goat2_fleet::admission::{
        AdmitContext, AdmitDecision, DrainState, FencedRefusal, PlacementKey,
    };
    use goat2_fleet::placement::{PlacementCandidate, PlacementRequirements};

    let (host, codex, dir) = make_host(sample_probe(
        None,
        vec![sample_model("gpt-6.1-terra", Some(false))],
    ))
    .await;
    let cwd = dir.path().display().to_string();
    let (_id, caller) = start_person_run(&host, &codex, "drain-ops", RuntimeMode::Auto, &cwd).await;

    assert_eq!(machine_drain_state(&host, "local-dev"), DrainState::Active);

    // Invalid node id fails closed.
    let (code, reason, _) = err_parts(cordon_machine(&host, "-invalid"));
    assert_eq!(code, ErrorCode::InvalidRequest);
    assert_eq!(reason, "invalid_node_id");

    // Cordon local host and confirm machine.status and host.status reflect it.
    let cordoned = ok_val(cordon_machine(&host, "local-dev"));
    assert_eq!(cordoned["drainState"], "cordoned");
    assert_eq!(cordoned["acceptingPlacements"], false);

    let ms = ok_val(
        host.mcp()
            .machine_status(&caller, MachineStatusArgs { node_id: None })
            .await,
    );
    assert_eq!(ms["machines"][0]["drainState"], "cordoned");

    let hs = ok_val(
        crate::mcp::host_status::execute(
            &host,
            HostStatusArgs {
                local: Some(true),
                placement: Some(HostStatusPlacementArgs::default()),
                ..Default::default()
            },
        )
        .await,
    );
    assert_eq!(hs["hosts"][0]["drainState"], "cordoned");
    assert!(hs["placement"]["eligible"].as_array().unwrap().is_empty());
    assert_eq!(
        hs["placement"]["skipped"][0]["reasons"],
        json!(["cordoned"])
    );
    assert!(hs["placement"].get("recommended").is_none());

    // Begin drain with 1 active run -> Draining; complete_drain fails with active_runs_remaining.
    let draining = ok_val(drain_machine(&host, "local-dev", Some(1)));
    assert_eq!(draining["drainState"], "draining");
    let (code, reason, _) = err_parts(complete_drain_machine(&host, "local-dev", Some(1)));
    assert_eq!(code, ErrorCode::FailedPrecondition);
    assert_eq!(reason, "active_runs_remaining");

    // Completing drain at 0 runs succeeds -> Drained.
    let drained = ok_val(complete_drain_machine(&host, "local-dev", Some(0)));
    assert_eq!(drained["drainState"], "drained");

    // Placement admission on host fences new keys while Drained.
    let key = PlacementKey {
        owner_key: "goal:host-test".to_owned(),
        attempt: 1,
        issued_at_ms: 1_790_000_000_000,
        fence: 9,
    };
    let ctx = AdmitContext {
        now_ms: 1_790_000_000_000,
        watermark_ms: 0,
        placer_rows: 0,
        cordoned: false,
        pending: 0,
        live: 0,
        max_threads: None,
    };
    assert!(matches!(
        admit_placement_for_host(&host, "local-dev", None, key.clone(), "p1", "dig", &ctx),
        AdmitDecision::RefusedFenced(row) if row.refused == Some(FencedRefusal::Cordoned)
    ));

    // Placement ranking excludes drained host and selects active remote candidate.
    let ranking = select_placement_target(
        &[
            PlacementCandidate {
                host_key: None,
                reachable: true,
                compatible: true,
                drain_state: machine_drain_state(&host, "local-dev"),
                pressure_level: None,
                load_per_core: Some(0.1),
                running: 0,
                pending: 0,
                heavy_slots: 0,
                max_threads: None,
                memory_free_ratio: Some(0.8),
                disk_available_bytes: Some(50 * (1 << 30)),
                platform_os: Some("linux".to_owned()),
                providers: vec![],
                relayed: false,
            },
            PlacementCandidate {
                host_key: Some("remote-worker".to_owned()),
                reachable: true,
                compatible: true,
                drain_state: DrainState::Active,
                pressure_level: None,
                load_per_core: Some(0.4),
                running: 1,
                pending: 0,
                heavy_slots: 1,
                max_threads: Some(4),
                memory_free_ratio: Some(0.5),
                disk_available_bytes: Some(50 * (1 << 30)),
                platform_os: Some("linux".to_owned()),
                providers: vec![],
                relayed: false,
            },
        ],
        &PlacementRequirements {
            prefer_direct: true,
            ..Default::default()
        },
    );
    assert_eq!(ranking.recommended, Some(Some("remote-worker".to_owned())));
    assert_eq!(ranking.skipped.len(), 1);

    // Uncordon restores Active state, placement eligibility, and admission.
    let active = ok_val(uncordon_machine(&host, "local-dev"));
    assert_eq!(active["drainState"], "active");
    assert_eq!(active["acceptingPlacements"], true);
    assert!(matches!(
        admit_placement_for_host(&host, "local-dev", None, key, "p1", "dig", &ctx),
        AdmitDecision::Admitted(_)
    ));
}

#[test]
fn corrupt_drain_state_file_fails_closed_and_preserves_disk_contents() {
    use super::machine::{DrainRegistryError, MachineDrainRegistry};
    use goat2_fleet::admission::{
        AdmitContext, AdmitDecision, DrainState, FencedRefusal, PlacementKey,
    };

    let dir = tempfile::tempdir().unwrap();
    let mesh_dir = dir.path().join("mesh");
    std::fs::create_dir_all(&mesh_dir).unwrap();
    let file_path = mesh_dir.join("drain-state.json");
    let corrupt_bytes = b"{not valid json!!!";
    std::fs::write(&file_path, corrupt_bytes).unwrap();

    let reg = MachineDrainRegistry::open(file_path.clone());
    assert!(reg.is_corrupt());
    assert!(reg.corrupt_reason().is_some());

    // Reads fail closed to Cordoned.
    assert_eq!(reg.state("node-1"), DrainState::Cordoned);

    // Placement admission fails closed with Cordoned.
    let key = PlacementKey {
        owner_key: "goal:corrupt".to_owned(),
        attempt: 1,
        issued_at_ms: 1_790_000_000_000,
        fence: 1,
    };
    let ctx = AdmitContext {
        now_ms: 1_790_000_000_000,
        watermark_ms: 0,
        placer_rows: 0,
        cordoned: false,
        pending: 0,
        live: 0,
        max_threads: None,
    };
    assert!(matches!(
        reg.admit_placement("node-1", None, key, "placer-a", "d1", &ctx),
        AdmitDecision::RefusedFenced(row) if row.refused == Some(FencedRefusal::Cordoned)
    ));

    // All mutations return StoreCorrupt and never overwrite the corrupt file on disk.
    assert!(matches!(
        reg.cordon("node-1"),
        Err(DrainRegistryError::StoreCorrupt(_))
    ));
    assert!(matches!(
        reg.uncordon("node-1"),
        Err(DrainRegistryError::StoreCorrupt(_))
    ));
    assert!(matches!(
        reg.begin_drain("node-1", 0),
        Err(DrainRegistryError::StoreCorrupt(_))
    ));
    assert!(matches!(
        reg.observe_active_runs("node-1", 0),
        Err(DrainRegistryError::StoreCorrupt(_))
    ));
    assert!(matches!(
        reg.complete_drain("node-1", 0),
        Err(DrainRegistryError::StoreCorrupt(_))
    ));
    assert_eq!(std::fs::read(&file_path).unwrap(), corrupt_bytes);

    // Invalid state value inside valid JSON also fails closed.
    let invalid_path = mesh_dir.join("invalid-state.json");
    std::fs::write(&invalid_path, br#"{"node-1":"bogus"}"#).unwrap();
    let reg_invalid = MachineDrainRegistry::open(invalid_path);
    assert!(reg_invalid.is_corrupt());
    assert_eq!(reg_invalid.state("node-1"), DrainState::Cordoned);
}

#[test]
fn unwritable_drain_persist_path_returns_error_and_rolls_back_memory_state() {
    use super::machine::{DrainRegistryError, MachineDrainRegistry};
    use goat2_fleet::admission::DrainState;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let dir = tempfile::tempdir().unwrap();
    let reg = MachineDrainRegistry::load(dir.path());
    assert!(!reg.is_corrupt());

    let notifications = Arc::new(AtomicUsize::new(0));
    let n_clone = notifications.clone();
    let _listener = reg.add_change_listener(Arc::new(move || {
        n_clone.fetch_add(1, Ordering::SeqCst);
    }));

    // Replace `<data_dir>/mesh` with a regular file so persistence fails reliably across OS/UID.
    let blocker = dir.path().join("mesh");
    std::fs::write(&blocker, b"not a directory").unwrap();

    // cordon fails with PersistFailed, rolls back to Active, and fires no notification.
    assert!(matches!(
        reg.cordon("node-1"),
        Err(DrainRegistryError::PersistFailed(_))
    ));
    assert_eq!(reg.state("node-1"), DrainState::Active);
    assert_eq!(notifications.load(Ordering::SeqCst), 0);

    // begin_drain fails with PersistFailed and rolls back to Active.
    assert!(matches!(
        reg.begin_drain("node-1", 2),
        Err(DrainRegistryError::PersistFailed(_))
    ));
    assert_eq!(reg.state("node-1"), DrainState::Active);
    assert_eq!(notifications.load(Ordering::SeqCst), 0);

    // Remove the blocker: cordon persists cleanly, then block again and verify uncordon rolls back.
    std::fs::remove_file(&blocker).unwrap();
    assert_eq!(reg.cordon("node-1"), Ok(DrainState::Cordoned));
    assert_eq!(notifications.load(Ordering::SeqCst), 1);

    // Replace `<data_dir>/mesh/drain-state.json` with a directory so rename fails on uncordon.
    let state_file = blocker.join("drain-state.json");
    std::fs::remove_file(&state_file).unwrap();
    std::fs::create_dir(&state_file).unwrap();
    assert!(matches!(
        reg.uncordon("node-1"),
        Err(DrainRegistryError::PersistFailed(_))
    ));
    assert_eq!(
        reg.state("node-1"),
        DrainState::Cordoned,
        "failed uncordon must roll back in-memory state to Cordoned"
    );
    assert_eq!(notifications.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn draining_local_transitions_to_drained_on_zero_runs_and_unknown_remote_stays_draining() {
    use super::machine::{
        MachineDrainRegistry, complete_drain_machine, drain_machine, machine_drain_state,
    };
    use crate::api::HostStatusArgs;
    use goat2_fleet::admission::DrainState;

    let (host, _engine, dir) = make_host(sample_probe(
        None,
        vec![sample_model("gpt-6.1-terra", Some(false))],
    ))
    .await;

    // 1. Draining a remote machine with no cached status stays in Draining (never jumps to Drained).
    let remote_drain = ok_val(drain_machine(&host, "remote-unknown", None));
    assert_eq!(remote_drain["drainState"], "draining");
    assert!(remote_drain["activeRuns"].is_null());
    assert_eq!(
        machine_drain_state(&host, "remote-unknown"),
        DrainState::Draining
    );

    // Completing drain without known zero active runs also fails closed.
    let (code, reason, _) = err_parts(complete_drain_machine(&host, "remote-unknown", None));
    assert_eq!(code, ErrorCode::FailedPrecondition);
    assert_eq!(reason, "active_runs_remaining");
    assert_eq!(
        machine_drain_state(&host, "remote-unknown"),
        DrainState::Draining
    );

    // 2. Local machine put into Draining transitions automatically to Drained when host.status
    //    observes 0 live local active runs, and persists the transition cleanly.
    let local_draining = ok_val(drain_machine(&host, "local-dev", Some(1)));
    assert_eq!(local_draining["drainState"], "draining");
    assert_eq!(
        machine_drain_state(&host, "local-dev"),
        DrainState::Draining
    );

    let hs = ok_val(
        crate::mcp::host_status::execute(
            &host,
            HostStatusArgs {
                local: Some(true),
                ..Default::default()
            },
        )
        .await,
    );
    assert_eq!(hs["hosts"][0]["drainState"], "drained");
    assert_eq!(machine_drain_state(&host, "local-dev"), DrainState::Drained);
    assert_eq!(
        MachineDrainRegistry::load(dir.path()).state("local-dev"),
        DrainState::Drained,
        "Draining -> Drained transition must persist cleanly to disk"
    );
}

#[test]
fn agent_settings_boundary_rejects_person_only_keys_without_echoing_secrets() {
    use super::settings;

    let secret_payload = "super-secret-agent-boundary-value-424242";
    let person_only_keys = [
        "defaultExecutionMachine",
        "mcpServers",
        "goatBotAlerts",
        "keepAwakeWhileAgentsWork",
        "enableAgentThemeWrites",
        "cuaStrictInputGuards",
        "enableComputerScreenCapture",
        "finalConfirm",
        "enableAgentBrowserAccess",
        "showAgentCursor",
        "vaultFenceEnabled",
        "enforceWorkspaceTransferInFullAccess",
        "browserCaptureRedaction",
        "cursorNameLabel",
        "cursorWindowBorder",
        "memoryEnabled",
        "memorySyncEnabled",
        "memoryEpisodicRetention",
        "memoryDreamEnabled",
        "memoryDreamRequireL1Approval",
        "memorySemanticEnabled",
        "directMode",
        "proactiveBot",
        "publicWebhookBaseUrl",
    ];

    for key in person_only_keys {
        assert!(settings::is_known_key(key), "expected known key: {key}");
        assert!(
            !settings::is_agent_writable(key),
            "expected person-only key: {key}"
        );

        let mut patch = Map::new();
        patch.insert(
            key.to_owned(),
            json!({ "token": secret_payload, "apiKey": SAMPLE_TOKEN }),
        );

        let validate_err = settings::validate_patch(&patch).unwrap_err();
        assert_eq!(validate_err.code, ErrorCode::PermissionDenied, "{key}");
        assert_eq!(validate_err.reason, "setting_not_allowed", "{key}");
        assert!(!validate_err.message.contains(secret_payload), "{key}");
        assert!(!validate_err.message.contains(SAMPLE_TOKEN), "{key}");

        let frame_err =
            settings::build_update_frame("req-1".to_owned(), "crid-1".to_owned(), &patch)
                .unwrap_err();
        assert_eq!(frame_err.code, ErrorCode::PermissionDenied, "{key}");
        assert_eq!(frame_err.reason, "setting_not_allowed", "{key}");
        assert!(!frame_err.message.contains(secret_payload), "{key}");
        assert!(!frame_err.message.contains(SAMPLE_TOKEN), "{key}");

        let cli_err = settings::parse_cli_value(key, secret_payload).unwrap_err();
        assert_eq!(cli_err.code, ErrorCode::PermissionDenied, "{key}");
        assert_eq!(cli_err.reason, "setting_not_allowed", "{key}");
        assert!(!cli_err.message.contains(secret_payload), "{key}");
    }
}

#[test]
fn setting_descriptors_match_all_host_settings_fields_with_zero_drift() {
    use std::collections::BTreeSet;

    use goat2_contracts::{HostSettings, WorktreeCleanup};

    use super::settings;

    let descriptors = settings::all_setting_descriptors();
    // 41 on goat2 + mcpLazyStartServers (PERF-P0-09) + enableAgentBrowserAccess (Part 6A-4) + directMode (TS-1) + remoteLiveAccess (2026-12-09)
    // + blockedBrowserHosts (Track 6A-2) + notifications (#4885, person only) + mcpEagerServers (Perf-R5) + finalConfirm (person only) + proactiveBot (#5428, person only)
    // + promptSuggestions (composer next-prompt suggestions, agent writable).
    // + memoryDreamAuthorizedProviders (#5494, person only) + memoryDreamModel (#5506, person only).
    // + allowedModelProviders (PRD Part 2, person only).
    // + enableComputerScreenCapture (Part 90 G-01, person only).
    // + modelFavorites (#6330, person only).
    // + keepAwakeDisplay (display sleep inhibition toggle, person only).
    // + hubStandbyReplication and hubStandbyMachines (standby copies of bots, person only).
    // + the eight account settings (multi-account PR 1, person only).
    // + publicWebhookBaseUrl (#6402, person only).
    // + artifactStorageLimitGiB (artifact library, person only).
    // + automaticUpdateWindow (#7237, person only).
    // + vaultFenceEnabled (SV-6B, person only).
    // + browserCaptureRedaction (person only).
    // + the four limits of project servers (person only).
    // + enforceWorkspaceTransferInFullAccess (person only).
    assert_eq!(descriptors.len(), 78);

    let descriptor_keys: BTreeSet<&str> = descriptors.iter().map(|d| d.key).collect();
    assert_eq!(
        descriptor_keys.len(),
        descriptors.len(),
        "duplicate descriptor keys detected"
    );

    // Every field serialized by HostSettings::default() must be covered by a descriptor.
    let default_val = serde_json::to_value(HostSettings::default()).unwrap();
    let default_keys: BTreeSet<&str> = default_val
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    for key in &default_keys {
        assert!(
            descriptor_keys.contains(key),
            "HostSettings default field '{key}' missing from all_setting_descriptors()"
        );
    }

    // Populate optional fields (worktree_cleanup / cli_proxy_endpoint / lan_connections / direct_mode skip when None,
    // memory_dream_authorized_providers / allowed_model_providers / model_favorites when empty) to verify exact 1-to-1 parity.
    let populated = HostSettings {
        worktree_cleanup: Some(WorktreeCleanup::Off),
        cli_proxy_endpoint: Some("http://127.0.0.1:8317".to_owned()),
        lan_connections: Some(false),
        automatic_update_window: goat2_contracts::AutomaticUpdateWindow::new(240, 300),
        public_webhook_base_url: Some("https://hooks.example.com".to_owned()),
        direct_mode: Some(goat2_contracts::DirectMode::Tailnet),
        memory_dream_authorized_providers: vec!["codex".to_owned()],
        allowed_model_providers: vec!["codex".to_owned()],
        model_favorites: vec![goat2_contracts::ModelFavorite {
            provider: "codex".to_owned(),
            model: "gpt-6-luna".to_owned(),
        }],
        // Left out of the JSON while true (its default).
        enable_computer_screen_capture: false,
        // Left out of the JSON while false (their default).
        keep_awake_display: true,
        vault_fence_enabled: true,
        enforce_workspace_transfer_in_full_access: true,
        artifact_storage_limit_gib: 20,
        project_server_idle_minutes: 45,
        project_server_max_per_project: 2,
        project_server_max_global: 5,
        project_server_memory_cap_mib: 1024,
        // Left out of the JSON while off and empty (their defaults).
        hub_standby_replication: true,
        hub_standby_machines: vec!["m2".to_owned()],
        driver_default_accounts: [("codex".to_owned(), "codex_work".to_owned())].into(),
        provider_account_order: [("codex".to_owned(), vec!["codex_work".to_owned()])].into(),
        paused_accounts: [("codex".to_owned(), vec!["codex_old".to_owned()])].into(),
        // Left out of the JSON while true (its default).
        automatic_account_switching: false,
        exclude_api_keys_from_auto_switch: false,
        codex_allow_extra_credits: true,
        running_session_switch_policy: Some(goat2_contracts::RunningSessionSwitchPolicy::Keep),
        claude_oauth_usage_checks: true,
        ..HostSettings::default()
    };
    let populated_val = serde_json::to_value(populated).unwrap();
    let host_settings_keys: BTreeSet<&str> = populated_val
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        descriptor_keys, host_settings_keys,
        "SettingDescriptor list drifted from HostSettings fields"
    );

    let mut agent_count = 0usize;
    let mut person_count = 0usize;
    for desc in descriptors {
        assert!(settings::is_known_key(desc.key), "{}", desc.key);
        assert_eq!(
            settings::is_agent_writable(desc.key),
            desc.agent_writable,
            "{}",
            desc.key
        );
        assert!(!desc.value_type.is_empty(), "{}", desc.key);
        assert!(!desc.description.is_empty(), "{}", desc.key);
        if desc.agent_writable {
            agent_count += 1;
        } else {
            person_count += 1;
        }

        // Verify camelCase serialization of SettingDescriptor.
        let serialized = serde_json::to_value(desc).unwrap();
        assert_eq!(serialized["key"], desc.key);
        assert_eq!(serialized["valueType"], desc.value_type);
        assert_eq!(serialized["agentWritable"], desc.agent_writable);
        assert_eq!(serialized["description"], desc.description);
    }
    // promptSuggestions made 21 agent-writable.
    assert_eq!(agent_count, 21);
    // memoryDreamAuthorizedProviders, memoryDreamModel, and allowedModelProviders made 33 person-only;
    // enableComputerScreenCapture (Part 90 G-01) made 34 and defaultExecutionMachine (#6216) made 35.
    // modelFavorites (#6330) made 36 and keepAwakeDisplay 37.
    // hubStandbyReplication and hubStandbyMachines made 39.
    // The eight account settings made 47.
    // publicWebhookBaseUrl (#6402) made 48, automaticUpdateWindow (#7237) 49 and artifactStorageLimitGiB 50.
    // vaultFenceEnabled (SV-6B) made 51.
    // browserCaptureRedaction made 52, the four limits of project servers 56.
    // enforceWorkspaceTransferInFullAccess made 57.
    assert_eq!(person_count, 57);
}

#[test]
fn human_settings_patch_and_frame_cover_all_twenty_update_settings_fields() {
    use goat2_contracts::{
        AgentToolListing, CursorNameLabel, GoatBotAlertsKnown, MemoryEpisodicRetention,
        SnoozePresetInput, WorktreeCleanupPatch, WorktreeKeepWhenKnown,
    };

    use super::settings;

    // Empty patch is refused.
    let empty_err = settings::validate_human_patch(&Map::new()).unwrap_err();
    assert_eq!(empty_err.code, ErrorCode::InvalidRequest);
    assert_eq!(empty_err.reason, "empty_patch");

    // Unknown key is refused with redacted key name and never echoes raw value.
    let secret_payload = "human-patch-secret-never-echo-55555";
    let mut unknown_patch = Map::new();
    unknown_patch.insert(format!("badKey_{SAMPLE_TOKEN}"), json!(secret_payload));
    let unknown_err = settings::validate_human_patch(&unknown_patch).unwrap_err();
    assert_eq!(unknown_err.code, ErrorCode::InvalidRequest);
    assert_eq!(unknown_err.reason, "unknown_setting");
    assert!(!unknown_err.message.contains(SAMPLE_TOKEN));
    assert!(!unknown_err.message.contains(secret_payload));

    // Combine agent-writable and person-only fields in one human update.
    let mut patch = Map::new();
    patch.insert("defaultExecutionMachine".to_owned(), json!("hub"));
    patch.insert("computerUseEnabled".to_owned(), json!(false));
    patch.insert("newWorktreesStartFromOrigin".to_owned(), json!(false));
    patch.insert("sourceControlWritingStyle".to_owned(), json!("custom"));
    patch.insert(
        "sourceControlCustomInstructions".to_owned(),
        json!("  brief  "),
    );
    patch.insert("followChangeRequestTemplates".to_owned(), json!(false));
    patch.insert(
        "textGenerationModelSelection".to_owned(),
        json!({ "instanceId": "codex", "model": "gpt-6-luna" }),
    );
    patch.insert(
        "threadTitleInstructions".to_owned(),
        json!("  Keep titles short  "),
    );
    patch.insert("disabledGlobalSkills".to_owned(), json!(["goat:demo"]));
    patch.insert("disabledBuiltInSkills".to_owned(), json!(["browser"]));
    patch.insert("agentToolListing".to_owned(), json!("full"));
    patch.insert(
        "storageCleanup".to_owned(),
        json!({ "worktreeKeepWhen": "tracked-changes", "worktreeAfterDays": 14 }),
    );
    patch.insert("worktreeCleanup".to_owned(), json!({ "mode": "off" }));
    patch.insert(
        "snoozePresets".to_owned(),
        json!([{ "kind": "after", "minutes": 30 }]),
    );
    patch.insert("snoozeLimitedThreads".to_owned(), json!(true));
    patch.insert("autoResumeLimitedThreads".to_owned(), json!(true));
    patch.insert("sidebarAutoSettleOnMerge".to_owned(), json!(false));
    patch.insert("sidebarAutoSettleKeepPullRequests".to_owned(), json!(true));
    patch.insert("goatBotAlerts".to_owned(), json!("needs_you_and_results"));
    patch.insert("keepAwakeWhileAgentsWork".to_owned(), json!(false));
    patch.insert("keepAwakeDisplay".to_owned(), json!(true));
    patch.insert("artifactStorageLimitGiB".to_owned(), json!(20));
    patch.insert("projectServerIdleMinutes".to_owned(), json!(45));
    patch.insert("projectServerMaxPerProject".to_owned(), json!(2));
    patch.insert("projectServerMaxGlobal".to_owned(), json!(5));
    patch.insert("projectServerMemoryCapMiB".to_owned(), json!(1024));
    patch.insert("hubStandbyReplication".to_owned(), json!(true));
    patch.insert("hubStandbyMachines".to_owned(), json!(["m2"]));
    patch.insert(
        "driverDefaultAccounts".to_owned(),
        json!({ "codex": "codex_work" }),
    );
    patch.insert(
        "providerAccountOrder".to_owned(),
        json!({ "codex": ["codex_work", "codex"] }),
    );
    patch.insert(
        "pausedAccounts".to_owned(),
        json!({ "codex": ["codex_old"], "claudeAgent": [] }),
    );
    patch.insert("automaticAccountSwitching".to_owned(), json!(false));
    patch.insert("excludeApiKeysFromAutoSwitch".to_owned(), json!(false));
    patch.insert("codexAllowExtraCredits".to_owned(), json!(true));
    patch.insert("runningSessionSwitchPolicy".to_owned(), json!("restart"));
    patch.insert("claudeOAuthUsageChecks".to_owned(), json!(true));
    patch.insert("enableAgentThemeWrites".to_owned(), json!(true));
    patch.insert("showAgentCursor".to_owned(), json!(false));
    patch.insert("cursorNameLabel".to_owned(), json!("always"));
    patch.insert("browserCaptureRedaction".to_owned(), json!("off"));
    patch.insert("cursorWindowBorder".to_owned(), json!(false));
    patch.insert("cuaStrictInputGuards".to_owned(), json!(false));
    patch.insert("enableComputerScreenCapture".to_owned(), json!(false));
    patch.insert("vaultFenceEnabled".to_owned(), json!(true));
    patch.insert(
        "enforceWorkspaceTransferInFullAccess".to_owned(),
        json!(true),
    );
    patch.insert("enableAgentBrowserAccess".to_owned(), json!(false));
    patch.insert("memoryEnabled".to_owned(), json!(false));
    patch.insert("memorySyncEnabled".to_owned(), json!(true));
    patch.insert("memoryEpisodicRetention".to_owned(), json!("30d"));
    patch.insert("memoryDreamEnabled".to_owned(), json!(false));
    patch.insert("memoryDreamRequireL1Approval".to_owned(), json!(false));
    patch.insert("memorySemanticEnabled".to_owned(), json!(false));
    patch.insert("automaticGitFetchInterval".to_owned(), json!(60_000));
    patch.insert("lanConnections".to_owned(), json!(true));
    patch.insert(
        "publicWebhookBaseUrl".to_owned(),
        json!("https://hooks.example.com"),
    );
    patch.insert("directMode".to_owned(), json!("tailnet"));
    patch.insert("providerOrder".to_owned(), json!(["omo", "pi", "codex"]));

    settings::validate_human_patch(&patch).unwrap();
    let frame = settings::build_human_update_frame(
        "human-req-1".to_owned(),
        "human-crid-1".to_owned(),
        &patch,
    )
    .unwrap();

    match frame {
        ClientFrame::UpdateSettings {
            req_id,
            client_request_id,
            goat_bot_alerts,
            storage_cleanup,
            worktree_cleanup,
            snooze_presets,
            snooze_limited_threads,
            auto_resume_limited_threads,
            sidebar_auto_settle_on_merge,
            sidebar_auto_settle_keep_pull_requests,
            keep_awake_while_agents_work,
            keep_awake_display,
            artifact_storage_limit_gib,
            project_server_idle_minutes,
            project_server_max_per_project,
            project_server_max_global,
            project_server_memory_cap_mib,
            hub_standby_replication,
            hub_standby_machines,
            lan_connections,
            public_webhook_base_url,
            direct_mode,
            automatic_runtime_updates,
            automatic_server_updates,
            automatic_update_window,
            computer_use_enabled,
            show_agent_cursor,
            cursor_name_label,
            cursor_window_border,
            cua_strict_input_guards,
            enable_computer_screen_capture,
            final_confirm: _,
            vault_fence_enabled,
            enforce_workspace_transfer_in_full_access,
            default_execution_machine,
            prompt_suggestions: _,
            enable_agent_browser_access,
            memory_enabled,
            memory_sync_enabled,
            memory_episodic_retention,
            memory_dream_enabled,
            memory_dream_require_l1_approval,
            memory_dream_model: _,
            memory_dream_authorized_providers: _,
            memory_semantic_enabled,
            automatic_git_fetch_interval,
            new_worktrees_start_from_origin,
            text_generation_model_selection,
            source_control_writing_style,
            github_account_choices: _,
            github_account_choice_patch: _,
            pull_request_watch_policy: _,
            source_control_custom_instructions,
            follow_change_request_templates,
            thread_title_instructions,
            disabled_global_skills,
            agent_tool_listing,
            enable_agent_theme_writes,
            mcp_lazy_start_servers,
            mcp_eager_servers,
            disabled_built_in_skills,
            provider_order,
            set_model_favorites,
            allowed_model_providers: _,
            remote_live_access: _,
            notifications: _,
            proactive_bot: _,
            machine: _,
            blocked_browser_hosts: _,
            browser_capture_redaction,
            driver_default_accounts,
            provider_account_order,
            paused_accounts,
            automatic_account_switching,
            exclude_api_keys_from_auto_switch,
            codex_allow_extra_credits,
            running_session_switch_policy,
            claude_oauth_usage_checks,
        } => {
            assert_eq!(
                driver_default_accounts.expect("defaults set")["codex"],
                "codex_work"
            );
            assert_eq!(
                provider_account_order.expect("order set")["codex"],
                ["codex_work", "codex"]
            );
            // An empty list means nothing is paused, so it is not kept.
            let paused = paused_accounts.expect("paused set");
            assert_eq!(paused.len(), 1);
            assert_eq!(paused["codex"], ["codex_old"]);
            assert_eq!(automatic_account_switching, Some(false));
            assert_eq!(exclude_api_keys_from_auto_switch, Some(false));
            assert_eq!(codex_allow_extra_credits, Some(true));
            assert_eq!(
                running_session_switch_policy,
                Some(goat2_contracts::RunningSessionSwitchPolicy::Restart)
            );
            assert_eq!(claude_oauth_usage_checks, Some(true));
            assert_eq!(req_id, "human-req-1");
            assert_eq!(client_request_id, "human-crid-1");
            assert_eq!(
                goat_bot_alerts,
                Some(GoatBotAlertsKnown::NeedsYouAndResults)
            );
            let cleanup = storage_cleanup.expect("storage_cleanup set");
            assert_eq!(
                cleanup.worktree_keep_when,
                Some(WorktreeKeepWhenKnown::TrackedChanges)
            );
            assert_eq!(cleanup.worktree_after_days, Some(Some(14)));
            assert_eq!(worktree_cleanup, Some(Some(WorktreeCleanupPatch::Off)));
            assert_eq!(
                snooze_presets,
                Some(vec![SnoozePresetInput::After { minutes: 30 }])
            );
            assert_eq!(snooze_limited_threads, Some(true));
            assert_eq!(auto_resume_limited_threads, Some(true));
            assert_eq!(sidebar_auto_settle_on_merge, Some(false));
            assert_eq!(sidebar_auto_settle_keep_pull_requests, Some(true));
            assert_eq!(keep_awake_while_agents_work, Some(false));
            assert_eq!(keep_awake_display, Some(true));
            assert_eq!(artifact_storage_limit_gib, Some(20));
            assert_eq!(project_server_idle_minutes, Some(45));
            assert_eq!(project_server_max_per_project, Some(2));
            assert_eq!(project_server_max_global, Some(5));
            assert_eq!(project_server_memory_cap_mib, Some(1024));
            assert_eq!(hub_standby_replication, Some(true));
            assert_eq!(hub_standby_machines, Some(vec!["m2".to_owned()]));
            assert_eq!(lan_connections, Some(true));
            assert_eq!(
                public_webhook_base_url.as_deref(),
                Some("https://hooks.example.com")
            );
            assert_eq!(direct_mode, Some(goat2_contracts::DirectMode::Tailnet));
            assert_eq!(default_execution_machine.as_deref(), Some("hub"));
            assert_eq!(automatic_runtime_updates, None);
            assert_eq!(automatic_server_updates, None);
            assert_eq!(automatic_update_window, None);
            assert_eq!(computer_use_enabled, Some(false));
            assert_eq!(show_agent_cursor, Some(false));
            assert_eq!(cursor_name_label, Some(CursorNameLabel::Always));
            assert_eq!(
                browser_capture_redaction,
                Some(goat2_contracts::browser_capture_redaction::BrowserCaptureRedaction::Off)
            );
            assert_eq!(cursor_window_border, Some(false));
            assert_eq!(cua_strict_input_guards, Some(false));
            assert_eq!(enable_computer_screen_capture, Some(false));
            assert_eq!(vault_fence_enabled, Some(true));
            assert_eq!(enforce_workspace_transfer_in_full_access, Some(true));
            assert_eq!(enable_agent_browser_access, Some(false));
            assert_eq!(memory_enabled, Some(false));
            assert_eq!(memory_sync_enabled, Some(true));
            assert_eq!(
                memory_episodic_retention,
                Some(MemoryEpisodicRetention::Days30)
            );
            assert_eq!(memory_dream_enabled, Some(false));
            assert_eq!(memory_dream_require_l1_approval, Some(false));
            assert_eq!(memory_semantic_enabled, Some(false));
            assert_eq!(automatic_git_fetch_interval, Some(60_000));
            assert_eq!(new_worktrees_start_from_origin, Some(false));
            assert_eq!(
                source_control_writing_style,
                Some(goat2_contracts::SourceControlWritingStyle::Custom)
            );
            assert_eq!(source_control_custom_instructions.as_deref(), Some("brief"));
            assert_eq!(follow_change_request_templates, Some(false));
            assert_eq!(
                text_generation_model_selection,
                Some(ModelSelection {
                    instance_id: "codex".into(),
                    model: "gpt-6-luna".into(),
                    options: None,
                })
            );
            assert_eq!(
                thread_title_instructions,
                Some("Keep titles short".to_owned())
            );
            assert_eq!(disabled_global_skills, Some(vec!["goat:demo".to_owned()]));
            assert_eq!(agent_tool_listing, Some(AgentToolListing::Full));
            assert_eq!(enable_agent_theme_writes, Some(true));
            assert_eq!(mcp_lazy_start_servers, None);
            assert_eq!(mcp_eager_servers, None);
            assert_eq!(disabled_built_in_skills, Some(vec!["browser".to_owned()]));
            assert_eq!(
                provider_order,
                Some(vec!["omo".to_owned(), "pi".to_owned(), "codex".to_owned()])
            );
            assert_eq!(set_model_favorites, None);
        }
        other => panic!("expected ClientFrame::UpdateSettings, got {other:?}"),
    }

    // Invalid person-only enum values fail cleanly without echoing secrets.
    for (key, bad_val) in [
        ("goatBotAlerts", json!(secret_payload)),
        (
            "driverDefaultAccounts",
            json!({ "codex": secret_payload.repeat(3) }),
        ),
        ("pausedAccounts", json!({ "codex": ["a", "a"] })),
        ("runningSessionSwitchPolicy", json!(secret_payload)),
        ("codexAllowExtraCredits", json!(secret_payload)),
        ("cursorNameLabel", json!(secret_payload)),
        ("browserCaptureRedaction", json!(secret_payload)),
        ("vaultFenceEnabled", json!(secret_payload)),
        (
            "enforceWorkspaceTransferInFullAccess",
            json!(secret_payload),
        ),
        ("memoryEnabled", json!(secret_payload)),
        ("memoryEpisodicRetention", json!(secret_payload)),
        ("memoryDreamEnabled", json!(secret_payload)),
        ("memoryDreamRequireL1Approval", json!(secret_payload)),
        ("memorySemanticEnabled", json!(secret_payload)),
    ] {
        let mut bad = Map::new();
        bad.insert(key.to_owned(), bad_val);
        let err = settings::validate_human_patch(&bad).unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidRequest, "{key}");
        assert_eq!(err.reason, "invalid_setting_value", "{key}");
        assert!(!err.message.contains(secret_payload), "{key}");
    }
}

#[test]
fn human_mcp_servers_validation_and_dedicated_frames_emission() {
    use std::collections::BTreeMap;

    use goat2_contracts::{
        McpSecretInput, McpSecretSlot, McpSecretSource, McpServerConfig, McpServerInput,
    };

    use super::settings;

    let secret_marker = "mcp-secret-token-never-echo-999111";

    // Reject reserved "goat" (case-insensitive), bad names, bad secret inputs, unknown fields,
    // hasValue:false, and non-loopback HTTP URLs without echoing secret values.
    let invalid_cases = [
        json!({
            "goat": {
                "transport": "stdio",
                "command": "npx",
                "env": { "API_KEY": { "kind": "value", "value": secret_marker } }
            }
        }),
        json!({
            "GOAT": {
                "transport": "http",
                "url": "https://mcp.example.com/sse",
                "headers": { "Authorization": { "kind": "value", "value": secret_marker } }
            }
        }),
        json!({
            "Bad_Name": {
                "transport": "stdio",
                "command": "npx",
                "env": { "API_KEY": { "kind": "value", "value": secret_marker } }
            }
        }),
        json!({
            "linear": {
                "transport": "stdio",
                "command": "npx",
                "env": { "API_KEY": { "kind": "bogus", "value": secret_marker } }
            }
        }),
        json!({
            "linear": {
                "transport": "stdio",
                "command": "npx",
                "env": { "API_KEY": { "hasValue": false, "source": "stored" } }
            }
        }),
        json!({
            "linear": {
                "transport": "stdio",
                "command": "npx",
                "unexpectedField": secret_marker
            }
        }),
        json!({
            "linear": {
                "transport": "http",
                "url": "http://mcp.example.com/insecure",
                "headers": { "Authorization": { "kind": "value", "value": secret_marker } }
            }
        }),
    ];

    for bad_mcp in invalid_cases {
        let mut patch = Map::new();
        patch.insert("mcpServers".to_owned(), bad_mcp);
        let err = settings::validate_human_patch(&patch).unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidRequest);
        assert_eq!(err.reason, "invalid_setting_value");
        assert!(!err.message.contains(secret_marker), "{}", err.message);
    }

    // Valid mcpServers containing both a fresh McpServerInput and an exported McpServerConfig
    // (McpSecretSlot -> McpSecretInput::Keep) plus another setting.
    let mut patch = Map::new();
    patch.insert(
        "mcpServers".to_owned(),
        json!({
            "alpha": {
                "transport": "stdio",
                "enabled": true,
                "command": "npx",
                "args": ["-y", "alpha-mcp"],
                "env": {
                    "TOKEN": { "kind": "value", "value": secret_marker }
                }
            },
            "beta": {
                "transport": "http",
                "enabled": false,
                "url": "https://mcp.example.com/beta",
                "headers": {
                    "Authorization": { "hasValue": true, "source": "stored" }
                }
            }
        }),
    );
    patch.insert("memoryEnabled".to_owned(), json!(false));

    settings::validate_human_patch(&patch).unwrap();

    // Single-frame builder MUST refuse mcpServers explicitly rather than silently dropping it.
    let single_err =
        settings::build_human_update_frame("req".to_owned(), "crid".to_owned(), &patch)
            .unwrap_err();
    assert_eq!(single_err.code, ErrorCode::InvalidRequest);
    assert_eq!(single_err.reason, "mcp_servers_requires_dedicated_frames");
    assert!(!single_err.message.contains(secret_marker));

    // Multi-frame builder emits UpsertMcpServer for alpha & beta, RemoveMcpServer for obsolete
    // server "gamma", and UpdateSettings for memoryEnabled.
    let mut current = BTreeMap::new();
    current.insert(
        "beta".to_owned(),
        McpServerConfig::Http {
            enabled: true,
            url: "https://mcp.example.com/beta".to_owned(),
            headers: BTreeMap::from([(
                "Authorization".to_owned(),
                McpSecretSlot {
                    has_value: true,
                    source: McpSecretSource::Stored,
                    reference_provider: None,
                },
            )]),
        },
    );
    current.insert(
        "gamma".to_owned(),
        McpServerConfig::Stdio {
            enabled: true,
            command: "node".to_owned(),
            args: vec![],
            env: BTreeMap::new(),
        },
    );

    let frames =
        settings::build_human_update_frames("req-p", "crid-p", &patch, Some(&current)).unwrap();
    assert_eq!(frames.len(), 4);

    match &frames[0] {
        ClientFrame::UpsertMcpServer {
            req_id,
            client_request_id,
            name,
            server,
            ..
        } => {
            assert_eq!(req_id, "req-p-mcp-upsert-0");
            assert_eq!(client_request_id, "crid-p-mcp-upsert-0");
            assert_eq!(name, "alpha");
            assert_eq!(
                server,
                &McpServerInput::Stdio {
                    enabled: true,
                    command: "npx".to_owned(),
                    args: vec!["-y".to_owned(), "alpha-mcp".to_owned()],
                    env: BTreeMap::from([(
                        "TOKEN".to_owned(),
                        McpSecretInput::Value {
                            value: secret_marker.to_owned(),
                        },
                    )]),
                }
            );
        }
        other => panic!("expected UpsertMcpServer for alpha, got {other:?}"),
    }

    match &frames[1] {
        ClientFrame::UpsertMcpServer {
            req_id,
            client_request_id,
            name,
            server,
            ..
        } => {
            assert_eq!(req_id, "req-p-mcp-upsert-1");
            assert_eq!(client_request_id, "crid-p-mcp-upsert-1");
            assert_eq!(name, "beta");
            assert_eq!(
                server,
                &McpServerInput::Http {
                    enabled: false,
                    url: "https://mcp.example.com/beta".to_owned(),
                    headers: BTreeMap::from([("Authorization".to_owned(), McpSecretInput::Keep)]),
                }
            );
        }
        other => panic!("expected UpsertMcpServer for beta, got {other:?}"),
    }

    match &frames[2] {
        ClientFrame::RemoveMcpServer {
            req_id,
            client_request_id,
            name,
            ..
        } => {
            assert_eq!(req_id, "req-p-mcp-remove-0");
            assert_eq!(client_request_id, "crid-p-mcp-remove-0");
            assert_eq!(name, "gamma");
        }
        other => panic!("expected RemoveMcpServer for gamma, got {other:?}"),
    }

    match &frames[3] {
        ClientFrame::UpdateSettings {
            req_id,
            client_request_id,
            memory_enabled,
            ..
        } => {
            assert_eq!(req_id, "req-p-settings");
            assert_eq!(client_request_id, "crid-p-settings");
            assert_eq!(*memory_enabled, Some(false));
        }
        other => panic!("expected UpdateSettings, got {other:?}"),
    }
}

#[test]
fn parse_human_cli_value_supports_all_types_at_file_and_redacts_errors() {
    use super::settings;

    // Booleans (agent-writable & person-only).
    assert_eq!(
        settings::parse_human_cli_value("keepAwakeWhileAgentsWork", "off").unwrap(),
        json!(false)
    );
    assert_eq!(
        settings::parse_human_cli_value("memorySyncEnabled", "ON").unwrap(),
        json!(true)
    );
    assert_eq!(
        settings::parse_human_cli_value("memoryDreamEnabled", "off").unwrap(),
        json!(false)
    );
    assert_eq!(
        settings::parse_human_cli_value("memoryDreamRequireL1Approval", "false").unwrap(),
        json!(false)
    );
    assert_eq!(
        settings::parse_human_cli_value("memorySemanticEnabled", "true").unwrap(),
        json!(true)
    );
    assert_eq!(
        settings::parse_human_cli_value("showAgentCursor", "0").unwrap(),
        json!(false)
    );
    assert_eq!(
        settings::parse_human_cli_value("cursorWindowBorder", "1").unwrap(),
        json!(true)
    );

    // Strings & enums.
    assert_eq!(
        settings::parse_human_cli_value("goatBotAlerts", "off").unwrap(),
        json!("off")
    );
    assert_eq!(
        settings::parse_human_cli_value("cursorNameLabel", "always").unwrap(),
        json!("always")
    );
    assert_eq!(
        settings::parse_human_cli_value("memoryEpisodicRetention", "30d").unwrap(),
        json!("30d")
    );
    assert_eq!(
        settings::parse_human_cli_value("memoryEpisodicRetention", "never").unwrap(),
        json!("never")
    );
    assert_eq!(
        settings::parse_human_cli_value("memoryEpisodicRetention", "90d").unwrap(),
        json!("90d")
    );
    assert_eq!(
        settings::parse_human_cli_value("threadTitleInstructions", "Use short titles").unwrap(),
        json!("Use short titles")
    );

    // Structured JSON with numbers, arrays, objects, and null.
    assert_eq!(
        settings::parse_human_cli_value(
            "storageCleanup",
            r#"{"worktreeAfterDays": 30, "worktreeKeepRecent": 5}"#
        )
        .unwrap(),
        json!({ "worktreeAfterDays": 30, "worktreeKeepRecent": 5 })
    );
    assert_eq!(
        settings::parse_human_cli_value("worktreeCleanup", "null").unwrap(),
        Value::Null
    );
    assert_eq!(
        settings::parse_human_cli_value("disabledBuiltInSkills", r#"["browser"]"#).unwrap(),
        json!(["browser"])
    );

    // @path/to/file.json support using tempfile::tempdir().
    let dir = tempfile::tempdir().unwrap();
    let mcp_file = dir.path().join("mcp.json");
    std::fs::write(
        &mcp_file,
        r#"{"linear":{"transport":"http","url":"https://mcp.linear.app/sse","headers":{"Authorization":{"kind":"value","value":"file-secret-token-777"}}}}"#,
    )
    .unwrap();
    let parsed_mcp =
        settings::parse_human_cli_value("mcpServers", &format!("@{}", mcp_file.display())).unwrap();
    assert_eq!(parsed_mcp["linear"]["transport"], "http");
    assert_eq!(parsed_mcp["linear"]["url"], "https://mcp.linear.app/sse");

    // Empty @ path and missing file return invalid_setting_file.
    let empty_at = settings::parse_human_cli_value("mcpServers", "@").unwrap_err();
    assert_eq!(empty_at.code, ErrorCode::InvalidRequest);
    assert_eq!(empty_at.reason, "invalid_setting_file");

    let missing = settings::parse_human_cli_value(
        "mcpServers",
        &format!("@{}", dir.path().join("missing.json").display()),
    )
    .unwrap_err();
    assert_eq!(missing.code, ErrorCode::InvalidRequest);
    assert_eq!(missing.reason, "invalid_setting_file");

    // Oversized file (> 1 MiB) is rejected cleanly.
    let oversized_file = dir.path().join("huge.json");
    std::fs::write(&oversized_file, vec![b' '; 1024 * 1024 + 16]).unwrap();
    let oversized_err =
        settings::parse_human_cli_value("mcpServers", &format!("@{}", oversized_file.display()))
            .unwrap_err();
    assert_eq!(oversized_err.code, ErrorCode::InvalidRequest);
    assert_eq!(oversized_err.reason, "invalid_setting_file");

    // Invalid JSON file containing secret never leaks secret in error message.
    let secret_payload = "cli-file-secret-must-not-leak-888999";
    let bad_file = dir.path().join("bad.json");
    std::fs::write(&bad_file, format!(r#"{{"token": "{secret_payload}""#)).unwrap();
    let bad_file_err =
        settings::parse_human_cli_value("mcpServers", &format!("@{}", bad_file.display()))
            .unwrap_err();
    assert_eq!(bad_file_err.code, ErrorCode::InvalidRequest);
    assert_eq!(bad_file_err.reason, "invalid_setting_value");
    assert!(!bad_file_err.message.contains(secret_payload));

    // Inline secret payload in invalid value never leaks in error message.
    let bad_inline = settings::parse_human_cli_value("goatBotAlerts", secret_payload).unwrap_err();
    assert_eq!(bad_inline.code, ErrorCode::InvalidRequest);
    assert_eq!(bad_inline.reason, "invalid_setting_value");
    assert!(!bad_inline.message.contains(secret_payload));

    // Unknown key redacts embedded token pattern.
    let unknown_err =
        settings::parse_human_cli_value(&format!("bad_{SAMPLE_TOKEN}"), secret_payload)
            .unwrap_err();
    assert_eq!(unknown_err.code, ErrorCode::InvalidRequest);
    assert_eq!(unknown_err.reason, "unknown_setting");
    assert!(!unknown_err.message.contains(SAMPLE_TOKEN));
    assert!(!unknown_err.message.contains(secret_payload));
}

#[tokio::test]
async fn machine_cordon_drain_placement_mcp_handlers_enforce_gate_wake_fleet_and_block_remote_launch()
 {
    use crate::api::{
        MachineCompleteDrainArgs, MachineCordonArgs, MachineDrainArgs, MachinePlacementArgs,
        MachineUncordonArgs, WsHost,
    };
    use crate::mcp::remote_dispatch::{
        PeerRpcBody, PeerRpcRequest, RemoteWorkKind, handle_peer_rpc,
    };
    use crate::ws::peer::Peer;

    let (host, codex, dir) = make_host(sample_probe(
        None,
        vec![sample_model("gpt-6.1-terra", Some(false))],
    ))
    .await;
    let cwd = dir.path().display().to_string();
    let (_auto_id, auto_caller) =
        start_person_run(&host, &codex, "drain-auto", RuntimeMode::Auto, &cwd).await;
    let (full_id, full_caller) =
        start_person_run(&host, &codex, "drain-full", RuntimeMode::FullAccess, &cwd).await;

    // 1. Outside FullAccess, machine.cordon requires approval (NeedsHuman) and leaves state Active.
    let handoff = host
        .mcp()
        .machine_cordon(
            &auto_caller,
            MachineCordonArgs {
                node_id: Some("local-dev".into()),
                host: None,
                client_request_id: "cordon-auto-1".into(),
            },
        )
        .await;
    assert!(
        matches!(handoff, SurfaceResult::NeedsHuman { .. }),
        "expected NeedsHuman outside FullAccess, got {handoff:?}"
    );
    assert_eq!(
        super::machine::machine_drain_state(&host, "local-dev"),
        goat2_fleet::admission::DrainState::Active
    );

    // 2. Inside FullAccess, machine.cordon executes and immediately wakes watch_host_status (fleet).
    let mut fleet_watch = WsHost::watch_host_status(&host);
    let before_seq = *fleet_watch.borrow_and_update();

    let cordoned = ok_val(
        host.mcp()
            .machine_cordon(
                &full_caller,
                MachineCordonArgs {
                    node_id: Some("local-dev".into()),
                    host: None,
                    client_request_id: "cordon-full-1".into(),
                },
            )
            .await,
    );
    assert_eq!(cordoned["drainState"], "cordoned");
    assert_eq!(cordoned["acceptingPlacements"], false);

    tokio::time::timeout(Duration::from_secs(2), fleet_watch.changed())
        .await
        .expect("cordon must wake subscribe_fleet / watch_host_status immediately")
        .unwrap();
    assert!(*fleet_watch.borrow_and_update() > before_seq);

    // 3. machine.placement skips the cordoned local machine with reason "cordoned".
    let placement = ok_val(
        host.mcp()
            .machine_placement(&auto_caller, MachinePlacementArgs::default())
            .await,
    );
    assert!(placement["eligible"].as_array().unwrap().is_empty());
    assert_eq!(placement["skipped"][0]["reasons"], json!(["cordoned"]));
    assert!(placement.get("recommended").is_none());

    // 4. Remote launch RPC (PeerRpcBody::LaunchThread) fails closed with placement_cordoned.
    let rpc_resp = handle_peer_rpc(
        &host,
        &Peer {
            node_id: "bbbbbbbbbbbbbbbbbbbbbbbbbb".into(),
            name: "remote-peer".into(),
        },
        PeerRpcRequest {
            brain_fence: None,
            req_id: "rpc-1".into(),
            body: PeerRpcBody::LaunchThread {
                interaction_mode: None,
                caller_thread_id: full_id.clone(),
                caller_runtime_mode: RuntimeMode::FullAccess,
                correlation_id: "corr-cordon-1".into(),
                work_kind: RemoteWorkKind::Launch,
                title: "Blocked remote launch".into(),
                project_id: None,
                cwd: Some(cwd.clone()),
                scratch: None,
                model_selection: None,
                fallback_model_selection: None,
                account_selector: None,
                runtime_mode: Some(RuntimeMode::FullAccess),
                workspace_strategy: None,
                message: None,
                notify_on_completion: false,
                report_delivery: crate::api::ReportDeliveryMode::None,
                client_request_id: Some("rem-1".into()),
                caller_thread_title: None,
                launched_by: None,
                bot_work_kind: None,
                personal_origin: false,
                inside_origin: false,
                grant: None,
                attachments: Vec::new(),
            },
        },
    )
    .await;
    assert!(!rpc_resp.ok, "remote launch must fail closed when cordoned");
    let rpc_err = rpc_resp.error.expect("error payload");
    assert_eq!(rpc_err.code, ErrorCode::FailedPrecondition);
    assert_eq!(rpc_err.reason, "placement_cordoned");

    // 5. machine.drain (with active runs -> draining) & machine.complete_drain (refused while runs active).
    let drained = ok_val(
        host.mcp()
            .machine_drain(
                &full_caller,
                MachineDrainArgs {
                    node_id: Some("local-dev".into()),
                    host: None,
                    client_request_id: "drain-full-1".into(),
                },
            )
            .await,
    );
    assert_eq!(drained["drainState"], "draining");
    let (code, reason, _) = err_parts(
        host.mcp()
            .machine_complete_drain(
                &full_caller,
                MachineCompleteDrainArgs {
                    node_id: Some("local-dev".into()),
                    host: None,
                    client_request_id: "complete-drain-full-1".into(),
                },
            )
            .await,
    );
    assert_eq!(code, ErrorCode::FailedPrecondition);
    assert_eq!(reason, "active_runs_remaining");

    // 6. machine.uncordon restores Active state and placement eligibility.
    let uncordoned = ok_val(
        host.mcp()
            .machine_uncordon(
                &full_caller,
                MachineUncordonArgs {
                    node_id: Some("local-dev".into()),
                    host: None,
                    client_request_id: "uncordon-full-1".into(),
                },
            )
            .await,
    );
    assert_eq!(uncordoned["drainState"], "active");
    assert_eq!(uncordoned["acceptingPlacements"], true);

    let placement_after = ok_val(
        host.mcp()
            .machine_placement(&auto_caller, MachinePlacementArgs::default())
            .await,
    );
    assert_eq!(placement_after["eligible"].as_array().unwrap().len(), 1);
    assert!(placement_after["skipped"].as_array().unwrap().is_empty());
}

#[tokio::test]
async fn keyed_remote_launch_replays_after_cordon_and_outbound_launch_blocks_cordoned_target() {
    use crate::api::{MachineCordonArgs, ThreadLaunchArgs};
    use crate::mcp::remote_dispatch::{
        PeerRpcBody, PeerRpcRequest, RemoteWorkKind, handle_peer_rpc,
    };
    use crate::ws::peer::Peer;

    let (host, codex, dir) = make_host(sample_probe(
        None,
        vec![sample_model("gpt-6.1-terra", Some(false))],
    ))
    .await;
    let cwd = dir.path().display().to_string();
    let (full_id, full_caller) = start_person_run(
        &host,
        &codex,
        "cordon-replay",
        RuntimeMode::FullAccess,
        &cwd,
    )
    .await;
    let peer = Peer {
        node_id: "bbbbbbbbbbbbbbbbbbbbbbbbbb".into(),
        name: "remote-peer".into(),
    };
    struct BoundPeer;
    #[async_trait::async_trait]
    impl crate::mcp::remote_dispatch::PeerDialer for BoundPeer {
        async fn open_rpc_stream(
            &self,
            _host: &str,
        ) -> Result<
            crate::mcp::remote_dispatch::OpenedPeerStream,
            crate::mcp::remote_dispatch::RemoteDialError,
        > {
            Err(crate::mcp::remote_dispatch::RemoteDialError::UnknownPeer(
                "unused".into(),
            ))
        }
        fn is_bound_peer(&self, node_id: &str) -> bool {
            node_id == "bbbbbbbbbbbbbbbbbbbbbbbbbb"
        }
    }
    host.set_peer_dialer(std::sync::Arc::new(BoundPeer));

    // 1. Keyed remote launch succeeds while Active.
    let first_launch = handle_peer_rpc(
        &host,
        &peer,
        PeerRpcRequest {
            brain_fence: None,
            req_id: "rpc-launch-1".into(),
            body: PeerRpcBody::LaunchThread {
                interaction_mode: None,
                caller_thread_id: full_id.clone(),
                caller_runtime_mode: RuntimeMode::FullAccess,
                correlation_id: "corr-idem-1".into(),
                work_kind: RemoteWorkKind::Launch,
                title: "Keyed remote work".into(),
                project_id: None,
                cwd: Some(cwd.clone()),
                scratch: None,
                model_selection: None,
                fallback_model_selection: None,
                account_selector: None,
                runtime_mode: Some(RuntimeMode::FullAccess),
                workspace_strategy: None,
                message: None,
                notify_on_completion: false,
                report_delivery: crate::api::ReportDeliveryMode::None,
                client_request_id: Some("idem-key-1".into()),
                caller_thread_title: None,
                launched_by: None,
                bot_work_kind: None,
                personal_origin: false,
                inside_origin: false,
                grant: None,
                attachments: Vec::new(),
            },
        },
    )
    .await;
    assert!(
        first_launch.ok,
        "initial keyed launch must succeed: {first_launch:?}"
    );
    let launched_thread_id = first_launch
        .value
        .as_ref()
        .and_then(|v| v["threadId"].as_str())
        .expect("launched threadId")
        .to_owned();

    // 2. Cordon the local host (scope == "local").
    let cordoned = ok_val(
        host.mcp()
            .machine_cordon(
                &full_caller,
                MachineCordonArgs {
                    node_id: Some("local-dev".into()),
                    host: None,
                    client_request_id: "cordon-local-1".into(),
                },
            )
            .await,
    );
    assert_eq!(cordoned["drainState"], "cordoned");
    assert_eq!(cordoned["scope"], "local");

    // 3. Retrying with the SAME clientRequestId replays the existing receipt (deduplicated: true)
    //    even while cordoned, AND ReadThread / StatusThread still work on the existing thread!
    let replayed = handle_peer_rpc(
        &host,
        &peer,
        PeerRpcRequest {
            brain_fence: None,
            req_id: "rpc-launch-retry".into(),
            body: PeerRpcBody::LaunchThread {
                interaction_mode: None,
                caller_thread_id: full_id.clone(),
                caller_runtime_mode: RuntimeMode::FullAccess,
                correlation_id: "corr-idem-1-retry".into(),
                work_kind: RemoteWorkKind::Launch,
                title: "Keyed remote work".into(),
                project_id: None,
                cwd: Some(cwd.clone()),
                scratch: None,
                model_selection: None,
                fallback_model_selection: None,
                account_selector: None,
                runtime_mode: Some(RuntimeMode::FullAccess),
                workspace_strategy: None,
                message: None,
                notify_on_completion: false,
                report_delivery: crate::api::ReportDeliveryMode::None,
                client_request_id: Some("idem-key-1".into()),
                caller_thread_title: None,
                launched_by: None,
                bot_work_kind: None,
                personal_origin: false,
                inside_origin: false,
                grant: None,
                attachments: Vec::new(),
            },
        },
    )
    .await;
    assert!(
        replayed.ok,
        "retry of existing key must replay while cordoned: {replayed:?}"
    );
    let replay_val = replayed.value.expect("replayed value");
    assert_eq!(replay_val["threadId"], launched_thread_id);
    assert_eq!(replay_val["deduplicated"], true);

    let status_resp = handle_peer_rpc(
        &host,
        &peer,
        PeerRpcRequest {
            brain_fence: None,
            req_id: "rpc-status".into(),
            body: PeerRpcBody::StatusThread {
                caller_thread_id: full_id.clone(),
                thread_id: ThreadId::new(launched_thread_id.clone()),
            },
        },
    )
    .await;
    assert!(
        status_resp.ok,
        "StatusThread must still succeed while cordoned: {status_resp:?}"
    );

    let read_resp = handle_peer_rpc(
        &host,
        &peer,
        PeerRpcRequest {
            brain_fence: None,
            req_id: "rpc-read".into(),
            body: PeerRpcBody::ReadThread {
                caller_thread_id: full_id.clone(),
                thread_id: ThreadId::new(launched_thread_id),
                before: None,
                limit: Some(10),
            },
        },
    )
    .await;
    assert!(
        read_resp.ok,
        "ReadThread must still succeed while cordoned: {read_resp:?}"
    );

    // 4. A brand-new clientRequestId AND an unkeyed launch both fail closed with placement_cordoned.
    for (req_id, key) in [
        ("rpc-new-keyed", Some("idem-key-new".to_owned())),
        ("rpc-unkeyed", None),
    ] {
        let refused = handle_peer_rpc(
            &host,
            &peer,
            PeerRpcRequest {
                brain_fence: None,
                req_id: req_id.into(),
                body: PeerRpcBody::LaunchThread {
                    interaction_mode: None,
                    caller_thread_id: full_id.clone(),
                    caller_runtime_mode: RuntimeMode::FullAccess,
                    correlation_id: format!("corr-{req_id}"),
                    work_kind: RemoteWorkKind::Launch,
                    title: "New launch while cordoned".into(),
                    project_id: None,
                    cwd: Some(cwd.clone()),
                    scratch: None,
                    model_selection: None,
                    fallback_model_selection: None,
                    account_selector: None,
                    runtime_mode: Some(RuntimeMode::FullAccess),
                    workspace_strategy: None,
                    message: None,
                    notify_on_completion: false,
                    report_delivery: crate::api::ReportDeliveryMode::None,
                    client_request_id: key,
                    caller_thread_title: None,
                    launched_by: None,
                    bot_work_kind: None,
                    personal_origin: false,
                    inside_origin: false,
                    grant: None,
                    attachments: Vec::new(),
                },
            },
        )
        .await;
        assert!(!refused.ok, "{req_id} must fail closed when cordoned");
        let err = refused.error.expect("error");
        assert_eq!(err.code, ErrorCode::FailedPrecondition);
        assert_eq!(err.reason, "placement_cordoned");
    }

    // 5. Cordoning a remote nodeId (scope == "outbound_only") blocks outbound thread.launch to it.
    let remote_cordoned = ok_val(
        host.mcp()
            .machine_cordon(
                &full_caller,
                MachineCordonArgs {
                    node_id: Some("remote-worker-1".into()),
                    host: None,
                    client_request_id: "cordon-remote-1".into(),
                },
            )
            .await,
    );
    assert_eq!(remote_cordoned["drainState"], "cordoned");
    assert_eq!(remote_cordoned["scope"], "outbound_only");

    let outbound_res = host
        .mcp()
        .thread_launch(
            &full_caller,
            ThreadLaunchArgs {
                parent_thread_id: None,
                job_id: None,
                job_key: None,
                session_key: None,
                job_title: None,
                agent: None,
                capabilities: None,
                interaction_mode: None,
                host: Some("remote-worker-1".into()),
                title: "Outbound to cordoned peer".into(),
                project_id: None,
                cwd: Some(cwd),
                scratch: None,
                model_selection: None,
                runtime_mode: Some(RuntimeMode::FullAccess),
                workspace_strategy: None,
                message: None,
                notify_on_completion: None,
                linked: None,
                report_delivery: None,
                client_request_id: Some("outbound-cordoned-1".into()),
                generate_title: None,
                bot_work_kind: None,
                attachments: None,
            },
        )
        .await;
    let (code, reason, _) = err_parts(outbound_res);
    assert_eq!(code, ErrorCode::FailedPrecondition);
    assert_eq!(reason, "placement_cordoned");
}

#[tokio::test]
async fn plan_mode_hard_refuses_control_plane_writes_even_in_full_access() {
    let probe = sample_probe(None, vec![sample_model("gpt-6.1-terra", Some(false))]);
    let (host, codex, dir) = make_host(probe).await;
    codex.set_supports_plan_mode(true);
    let cwd = dir.path().display().to_string();
    let tid = host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
            context_records: None,
            interaction_mode: Some(goat2_contracts::ProviderInteractionMode::Plan),
            attachments: None,
            machine: None,
            req_id: "r-plan".into(),
            client_request_id: "ctrl-plan-start".into(),
            kind: ThreadKind::User,
            title: Some("ctrl-plan".into()),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            model_selection: Some(ModelSelection {
                instance_id: "codex".into(),
                model: "gpt-6.1-terra".into(),
                options: Some(vec![goat2_contracts::ProviderOptionSelection {
                    id: "interactionMode".to_owned(),
                    value: goat2_contracts::ProviderOptionSelectionValue::Text("plan".to_owned()),
                }]),
            }),
            runtime_mode: Some(RuntimeMode::FullAccess),
            cwd: Some(cwd),
            text: Some("plan".into()),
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
        if let Some(tok) = codex.calls().into_iter().rev().find_map(|c| match c {
            FakeCall::Start {
                thread_id,
                mcp_token,
                ..
            } if thread_id == tid => Some(mcp_token),
            _ => None,
        }) {
            break tok;
        }
        assert!(start.elapsed() < Duration::from_secs(10));
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    let grant = host.mcp().grant(&token).expect("token valid");
    let caller = loop {
        if let Ok(c) = host.mcp().caller(&grant).await {
            break c;
        }
        assert!(start.elapsed() < Duration::from_secs(10));
        tokio::time::sleep(Duration::from_millis(10)).await;
    };

    let denied = host
        .require_grant_with_timeout(
            &caller,
            crate::grants::Grant::TerminalOperate,
            "terminal.run",
            Duration::ZERO,
        )
        .await
        .unwrap_err();
    assert!(
        matches!(denied, SurfaceResult::Error { ref error } if error.reason == "capability_denied" && error.message.contains("Plan mode"))
    );
    // Plan mode keeps the terminal:read card even on a full-access thread.
    let read = host
        .require_grant_with_timeout(
            &caller,
            crate::grants::Grant::TerminalRead,
            "terminal.read",
            Duration::ZERO,
        )
        .await;
    assert!(
        matches!(read, Err(SurfaceResult::NeedsHuman { .. })),
        "Plan mode terminal.read must still ask: {read:?}"
    );

    let mut patch = Map::new();
    patch.insert("computerUseEnabled".to_owned(), json!(false));
    let res = host
        .mcp()
        .environment_settings_update(
            &caller,
            EnvironmentSettingsUpdateArgs {
                patch,
                client_request_id: "plan-settings-1".to_owned(),
                host: None,
            },
        )
        .await;
    assert!(
        matches!(
            res,
            SurfaceResult::Error { ref error }
                if error.code == ErrorCode::PermissionDenied
                    && error.reason == "plan_mode_read_only"
        ),
        "control-plane write in Plan mode must hard-refuse with plan_mode_read_only, got {res:?}"
    );
}

#[tokio::test]
async fn provider_diagnosis_and_addable_list_project_real_snapshots() {
    use crate::api::ProviderDiagnoseArgs;
    use crate::control::provider_diagnosis::{addable_list, diagnose};
    let (host, codex, _dir) = make_host(sample_probe(
        Some(SAMPLE_TOKEN),
        vec![sample_model("example", None)],
    ))
    .await;
    let result = ok_val(
        diagnose(
            &host,
            ProviderDiagnoseArgs {
                instance_id: Some("codex".into()),
                ..Default::default()
            },
        )
        .await,
    );
    assert_eq!(result["checkedBy"], "server");
    let row = &result["diagnoses"][0];
    assert_eq!(row["instanceId"], "codex");
    assert_eq!(row["driver"], "codex");
    assert_eq!(row["configured"], true);
    assert_eq!(row["ready"], true);
    assert!(
        row["checks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["id"] == "models" && c["status"] == "pass")
    );
    assert!(!result.to_string().contains(SAMPLE_TOKEN));
    let list = ok_val(addable_list(&host, Default::default()).await);
    assert!(
        list["environmentId"]
            .as_str()
            .is_some_and(|s| !s.is_empty())
    );
    let driver = &list["drivers"][0];
    assert_eq!(driver["driver"], "codex");
    assert_eq!(driver["install"]["state"], "installed");
    assert_eq!(driver["instances"][0]["auth"], "authenticated");
    codex.set_probe(Ok(ProviderProbeResult {
        slash_commands: None,
        skills: None,
        installed: false,
        ..sample_probe(None, vec![])
    }));
    let missing = ok_val(
        diagnose(
            &host,
            ProviderDiagnoseArgs {
                instance_id: Some("codex".into()),
                ..Default::default()
            },
        )
        .await,
    );
    assert_eq!(missing["diagnoses"][0]["ready"], false);
    assert_eq!(
        missing["diagnoses"][0]["checks"][1]["reason"],
        "executable_missing"
    );
    let missing = ok_val(
        diagnose(
            &host,
            ProviderDiagnoseArgs {
                instance_id: Some("absent".into()),
                ..Default::default()
            },
        )
        .await,
    );
    assert_eq!(
        missing["diagnoses"][0]["checks"][0]["reason"],
        "instance_missing"
    );
    let unknown = ok_val(
        diagnose(
            &host,
            ProviderDiagnoseArgs {
                driver: Some("unknown".into()),
                ..Default::default()
            },
        )
        .await,
    );
    assert_eq!(unknown["diagnoses"], json!([]));
    // `host` is now accepted for Pen 2 remote diagnosis; `cwd` stays refused at decode.
    assert!(
        serde_json::from_value::<ProviderDiagnoseArgs>(serde_json::json!({"host": "remote"}))
            .is_ok()
    );
    assert!(
        serde_json::from_value::<ProviderDiagnoseArgs>(serde_json::json!({"cwd": "/work"}))
            .is_err()
    );
    host.shutdown().await;
}

#[tokio::test]
async fn provider_diagnosis_returns_when_probe_hangs() {
    use crate::api::ProviderDiagnoseArgs;
    use crate::control::provider_diagnosis::diagnose;

    let (host, codex, _dir) = make_host(sample_probe(None, vec![])).await;
    let before = codex.probes();
    let hold = codex.hold_probes();
    let running_host = host.clone();
    let task = tokio::spawn(async move {
        diagnose(
            &running_host,
            ProviderDiagnoseArgs {
                instance_id: Some("codex".into()),
                ..Default::default()
            },
        )
        .await
    });
    tokio::time::timeout(Duration::from_secs(10), async {
        while codex.probes() == before {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("probe started");
    let result = tokio::time::timeout(
        crate::providers::REFRESH_ANSWER_WITHIN + Duration::from_secs(2),
        task,
    )
    .await
    .expect("diagnosis must answer within the refresh bound")
    .unwrap();
    let result = ok_val(result);
    assert!(
        result["diagnoses"][0]["checks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|check| check["reason"] == "timed_out")
    );
    hold.release();
    host.shutdown().await;
}

/// A machine that goes away keeps its last status cached (good numbers included); placement must skip it and pick
/// the next healthy machine, read heavy slots from each machine's sample (0 from an older peer that sends none),
/// and say why when nothing is left.
#[test]
fn a_lost_machine_with_a_cached_status_is_skipped_and_the_next_one_is_placed() {
    use super::machine::{remote_placement_candidate, select_placement_target};
    use goat2_fleet::admission::DrainState;
    use goat2_fleet::placement::PlacementRequirements;

    let status = |id: &str,
                  load: f64,
                  heavy: Option<u32>|
     -> goat2_host_peer::peer::PeerHostStatus {
        let mut sample = json!({
            "cpuPercent": 10, "memoryUsedBytes": 1, "memoryTotalBytes": 4, "loadPerCore": load,
            "disk": {"level": "ok", "since": "2026-12-09T00:00:00Z", "availableBytes": 1, "totalBytes": 2},
            "maxThreads": null,
            "pressure": {"level": "ok", "since": "2026-12-09T00:00:00Z", "reasons": [], "loadPerCore": load, "eventLoopDelayMs": null},
            "admission": {"running": 1, "waiting": 0, "waitingThreadIds": [], "maxRuns": null}
        });
        if let Some(heavy) = heavy {
            sample["heavySlots"] = json!(heavy);
        }
        serde_json::from_value(json!({
            "machine": {"nodeId": id, "name": id},
            "serverVersion": "x", "protocolVersion": 1, "minProtocolVersion": 1, "capabilities": [],
            "platform": "linux", "arch": "x86_64", "collectedAt": "2026-12-09T00:00:00Z",
            "admission": {"running": 1, "waiting": 0, "waitingThreadIds": [], "maxRuns": null},
            "sample": sample,
            "providers": []
        }))
        .expect("peer status")
    };
    // "fast" is an older peer (no heavySlots) with the best numbers; "steady" reports two held slots.
    let fast = status("fast", 0.05, None);
    let steady = status("steady", 0.60, Some(2));
    let candidates = |fast_online: bool, steady_online: bool| {
        vec![
            remote_placement_candidate(
                "fast".into(),
                Some(fast.clone()),
                fast_online,
                fast_online,
                DrainState::Active,
                false,
            ),
            remote_placement_candidate(
                "steady".into(),
                Some(steady.clone()),
                steady_online,
                steady_online,
                DrainState::Active,
                false,
            ),
        ]
    };
    let reqs = PlacementRequirements::default();

    let both = select_placement_target(&candidates(true, true), &reqs);
    assert_eq!(both.recommended, Some(Some("fast".to_owned())));
    let slots: Vec<(Option<&str>, u32)> = both
        .eligible
        .iter()
        .map(|r| (r.host_key.as_deref(), r.heavy_slots))
        .collect();
    // The older peer's missing heavySlots reads as 0 (its running run still counts as busy work).
    assert_eq!(slots, vec![(Some("fast"), 0), (Some("steady"), 2)]);

    // "fast" goes away: its cached status still looks best, but placement moves to "steady".
    let lost = select_placement_target(&candidates(false, true), &reqs);
    assert_eq!(lost.recommended, Some(Some("steady".to_owned())));
    let out = Value::Object(lost.to_json());
    assert_eq!(out["recommended"], "steady");
    assert_eq!(out["eligible"][0]["heavySlots"], 2);
    assert_eq!(
        out["skipped"],
        json!([{"host": "fast", "reasons": ["unreachable"]}])
    );
    assert!(out.get("noEligibleHost").is_none());

    // Both gone: no recommendation, and a structured reason.
    let none = select_placement_target(&candidates(false, false), &reqs);
    let out = Value::Object(none.to_json());
    assert!(out.get("recommended").is_none());
    assert_eq!(
        out["noEligibleHost"],
        json!({"code": "no_eligible_host", "candidates": 2, "reasons": {"unreachable": 2}})
    );

    // A machine never seen with a status is offered only while it is connected and online.
    // With a cached status only the fleet's Online state counts: an unlinked machine Pen still sees
    // online (probed, no open link) stays eligible; a connected link whose host went away does not.
    let cached = |online: bool, connected: bool| {
        remote_placement_candidate(
            "steady".into(),
            Some(steady.clone()),
            online,
            connected,
            DrainState::Active,
            false,
        )
    };
    let r = select_placement_target(&[cached(true, false)], &reqs);
    assert_eq!(r.recommended, Some(Some("steady".to_owned())));
    let r = select_placement_target(&[cached(false, true)], &reqs);
    assert_eq!(r.recommended, None);
    assert_eq!(
        r.skipped[0].reasons,
        vec![goat2_fleet::placement::PlacementExclusionReason::Unreachable]
    );
    let unseen = |online: bool, connected: bool| {
        remote_placement_candidate(
            "new".into(),
            None,
            online,
            connected,
            DrainState::Active,
            false,
        )
        .reachable
    };
    assert!(unseen(true, true));
    assert!(!unseen(false, true));
    assert!(!unseen(true, false));
}

/// P4-15: the fleet snapshot carries the control record (state, term, leader, voters, quorum and,
/// once set, Home) while it runs, and neither field without one or after it stops.
#[tokio::test]
async fn fleet_snapshot_carries_the_control_record_while_it_runs() {
    use crate::control_plane::{Command, ControlPlaneConfig, ControlPlaneHandle};
    use goat2_contracts::{FleetControlPlaneState, FleetHome, FleetSnapshot};

    let (host, _, _dir) = make_host(sample_probe(None, vec![])).await;
    let fleet = |host: &Host| -> FleetSnapshot { WsHost::fleet(host).unwrap().unwrap() };
    let before = fleet(&host);
    assert_eq!((before.control_plane, before.home), (None, None));
    assert!(
        !serde_json::to_string(&fleet(&host))
            .unwrap()
            .contains("controlPlane")
    );

    let cp_dir = tempfile::tempdir().unwrap();
    let cp = ControlPlaneHandle::start(ControlPlaneConfig::standalone(
        cp_dir.path().to_path_buf(),
        "local-dev".into(),
    ))
    .await
    .unwrap();
    assert!(host.mesh_state().control_plane().set(cp.clone()).is_ok());
    cp.wait_for_leader(Duration::from_secs(10)).await.unwrap();

    async fn wait_for(host: &Host, pred: impl Fn(&FleetSnapshot) -> bool) -> FleetSnapshot {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let snap = WsHost::fleet(host).unwrap().unwrap();
            if pred(&snap) {
                return snap;
            }
            assert!(Instant::now() < deadline, "fleet never matched: {snap:?}");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
    let snap = wait_for(&host, |s| {
        s.control_plane
            .as_ref()
            .is_some_and(|c| c.state == FleetControlPlaneState::Healthy)
    })
    .await;
    let c = snap.control_plane.unwrap();
    assert_eq!(c.leader_node_id.as_deref(), Some("local-dev"));
    assert_eq!(c.voter_node_ids, ["local-dev"]);
    assert_eq!(c.has_quorum, Some(true));
    assert!(c.term.is_some_and(|t| t >= 1));
    assert_eq!((c.home_node_id, snap.home), (None, None));

    cp.propose(Command::SetHome {
        machine: "local-dev".into(),
    })
    .await
    .unwrap();
    let snap = wait_for(&host, |s| s.home.is_some()).await;
    assert_eq!(
        snap.home,
        Some(FleetHome {
            node_id: "local-dev".into(),
            voter_count: 1,
            voter_node_ids: vec!["local-dev".into()],
            healthy: Some(true),
        })
    );
    assert_eq!(
        snap.control_plane.unwrap().home_node_id.as_deref(),
        Some("local-dev")
    );
    let wire = serde_json::to_value(fleet(&host)).unwrap();
    assert_eq!(wire["controlPlane"]["state"], "healthy");
    assert_eq!(wire["home"]["nodeId"], "local-dev");

    cp.shutdown().await;
    let after = fleet(&host);
    assert_eq!((after.control_plane, after.home), (None, None));
}

/// Lane O4: `POST /api/fleet/home` and `POST /api/fleet/home/step-down` enforce auth before body,
/// `deny_unknown_fields`, payload limits, honest `control_plane_disabled` refusal, live `SetHome`
/// with immediate `watch_host_status` wake, and solo step-down refusal.
#[tokio::test]
async fn fleet_home_http_routes_enforce_gate_and_wake_fleet_watch() {
    use crate::control::fleet_http::fleet_control_router;
    use crate::control_plane::{ControlPlaneConfig, ControlPlaneHandle};
    use crate::http_guard::HttpGuard;

    let (host, _, _dir) = make_host(sample_probe(None, vec![])).await;
    let token = "test-ui-token-hub-o4";
    let router = fleet_control_router(host.clone(), token.to_owned(), HttpGuard::for_server(0));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });

    let base = format!("http://{addr}");
    let client = reqwest::Client::new();

    // 1. Unauthenticated request is rejected BEFORE JSON parsing (401, not 400).
    let unauth = client
        .post(format!("{base}/api/fleet/home"))
        .body("not-json")
        .send()
        .await
        .unwrap();
    assert_eq!(unauth.status(), reqwest::StatusCode::UNAUTHORIZED);

    // 2. Unknown fields are rejected with 400 (`deny_unknown_fields`).
    let bad_field = client
        .post(format!("{base}/api/fleet/home"))
        .bearer_auth(token)
        .json(&serde_json::json!({ "nodeId": "local-dev", "unexpected": true }))
        .send()
        .await
        .unwrap();
    assert_eq!(bad_field.status(), reqwest::StatusCode::BAD_REQUEST);

    // 3. Oversized body is rejected with 413.
    let huge = client
        .post(format!("{base}/api/fleet/home"))
        .bearer_auth(token)
        .body("x".repeat(70 * 1024))
        .send()
        .await
        .unwrap();
    assert_eq!(huge.status(), reqwest::StatusCode::PAYLOAD_TOO_LARGE);

    // 4. With control plane disabled, POST /api/fleet/home returns 409 control_plane_disabled.
    let disabled_resp = client
        .post(format!("{base}/api/fleet/home"))
        .bearer_auth(token)
        .json(&serde_json::json!({ "nodeId": "local-dev" }))
        .send()
        .await
        .unwrap();
    assert_eq!(disabled_resp.status(), reqwest::StatusCode::CONFLICT);
    let disabled_body: serde_json::Value = disabled_resp.json().await.unwrap();
    assert_eq!(disabled_body["error"]["reason"], "control_plane_disabled");

    // 5. Start standalone control plane for this host's local machine id.
    let local_id = WsHost::fleet(&host).unwrap().unwrap().machines[0]
        .status
        .machine
        .node_id
        .clone();
    let cp_dir = tempfile::tempdir().unwrap();
    let cp = ControlPlaneHandle::start(ControlPlaneConfig::standalone(
        cp_dir.path().to_path_buf(),
        local_id.clone(),
    ))
    .await
    .unwrap();
    assert!(host.mesh_state().control_plane().set(cp.clone()).is_ok());
    cp.wait_for_leader(Duration::from_secs(10)).await.unwrap();

    // Watch host_status to prove POST /api/fleet/home wakes fleet subscribers immediately.
    let mut watch = WsHost::watch_host_status(&host);
    let before_seq = *watch.borrow_and_update();

    let ok_resp = client
        .post(format!("{base}/api/fleet/home"))
        .bearer_auth(token)
        .json(&serde_json::json!({ "nodeId": local_id }))
        .send()
        .await
        .unwrap();
    assert_eq!(ok_resp.status(), reqwest::StatusCode::OK);
    let ok_body: serde_json::Value = ok_resp.json().await.unwrap();
    assert_eq!(ok_body["status"], "ok");
    assert_eq!(ok_body["value"]["homeNodeId"], local_id);
    assert_eq!(ok_body["value"]["leaderTransferRequested"], false);
    assert_eq!(ok_body["value"]["handoverPending"], false);

    tokio::time::timeout(Duration::from_secs(2), watch.changed())
        .await
        .expect("fleet watch should wake immediately after SetHome")
        .unwrap();
    assert!(*watch.borrow_and_update() > before_seq);

    // 6. Step-down refuses on a 1-voter fleet with 409 cannot_step_down_solo.
    let step_resp = client
        .post(format!("{base}/api/fleet/home/step-down"))
        .bearer_auth(token)
        .json(&serde_json::json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(step_resp.status(), reqwest::StatusCode::CONFLICT);
    let step_body: serde_json::Value = step_resp.json().await.unwrap();
    assert_eq!(step_body["error"]["reason"], "cannot_step_down_solo");

    // 7. POST /api/fleet/voters enforces auth before body, deny_unknown_fields, odd quorum, and no-op Ok (#6394).
    let unauth_voters = client
        .post(format!("{base}/api/fleet/voters"))
        .body("not-json")
        .send()
        .await
        .unwrap();
    assert_eq!(unauth_voters.status(), reqwest::StatusCode::UNAUTHORIZED);

    let bad_voters = client
        .post(format!("{base}/api/fleet/voters"))
        .bearer_auth(token)
        .json(&serde_json::json!({ "voterNodeIds": [local_id], "extra": true }))
        .send()
        .await
        .unwrap();
    assert_eq!(bad_voters.status(), reqwest::StatusCode::BAD_REQUEST);

    let even_voters = client
        .post(format!("{base}/api/fleet/voters"))
        .bearer_auth(token)
        .json(&serde_json::json!({ "voterNodeIds": [local_id, "other-peer"] }))
        .send()
        .await
        .unwrap();
    assert_eq!(even_voters.status(), reqwest::StatusCode::BAD_REQUEST);
    let even_body: serde_json::Value = even_voters.json().await.unwrap();
    assert_eq!(even_body["error"]["reason"], "invalid_voter_count");

    let ok_voters = client
        .post(format!("{base}/api/fleet/voters"))
        .bearer_auth(token)
        .json(&serde_json::json!({ "voterNodeIds": [local_id] }))
        .send()
        .await
        .unwrap();
    assert_eq!(ok_voters.status(), reqwest::StatusCode::OK);
    let ok_voters_body: serde_json::Value = ok_voters.json().await.unwrap();
    assert_eq!(ok_voters_body["status"], "ok");
    assert_eq!(
        ok_voters_body["value"]["voterNodeIds"],
        serde_json::json!([local_id])
    );
    assert_eq!(ok_voters_body["value"]["changed"], false);

    cp.shutdown().await;
    server.abort();
}

#[test]
fn a_person_clears_the_public_webhook_address_and_a_bad_one_is_refused_unechoed() {
    use super::settings;

    let frame_value = |value: Value| {
        let mut patch = Map::new();
        patch.insert("publicWebhookBaseUrl".to_owned(), value);
        settings::validate_human_patch(&patch)?;
        match settings::build_human_update_frame("r".to_owned(), "c".to_owned(), &patch)? {
            goat2_contracts::ClientFrame::UpdateSettings {
                public_webhook_base_url,
                ..
            } => Ok(public_webhook_base_url),
            _ => unreachable!("an update_settings frame"),
        }
    };
    for cleared in [Value::Null, json!("")] {
        let value: Result<_, Box<crate::api::SurfaceError>> = frame_value(cleared);
        assert_eq!(value.unwrap().as_deref(), Some(""));
    }
    for refused in [
        json!("http://hooks.example.com"),
        json!("https://owner:hunter2@hooks.example.com"),
        json!("https://hooks.example.com/"),
        json!(7),
    ] {
        let err = frame_value(refused).unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidRequest);
        assert!(!err.message.contains("hunter2"));
    }
}
