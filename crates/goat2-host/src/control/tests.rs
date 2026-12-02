//! Unit and end-to-end host tests for the control-plane module (`control/*`):
//! per-path `settings.write` approval gating, `full-access` bypass, settings allowlist &
//! secret redaction, provider management, and machine control handlers.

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
    ProviderCheckArgs, ProviderSetDefaultArgs, ProviderSetEnabledArgs, SurfaceResult, WsHost,
};
use crate::core::{Host, HostOptions};
use crate::engine::fake::{FakeCall, FakeEngine, FakeScript};
use crate::stall::StallRecorder;
use crate::store::LaneAStore;

const VALID_PEN_NODE_ID: &str = "abcdefghijklmnopqrstuvwxyz";
const SAMPLE_TOKEN: &str = "sk-ant-api03-secretvalue1234567890abcdef";

fn sample_probe(message: Option<&str>, models: Vec<ServerProviderModel>) -> ProviderProbeResult {
    ProviderProbeResult {
        installed: true,
        version: Some("1.0.0".to_owned()),
        installed_version: None,
        cli: None,
        binary_path: None,
        status: ServerProviderState::Ready,
        auth: ServerProviderAuth {
            status: ServerProviderAuthStatus::Authenticated,
            auth_type: None,
            label: None,
            email: None,
            action: None,
            can_logout: None,
            subscription_sharing: None,
            profile_id: None,
            workspace_id: None,
            endpoint: None,
        },
        models,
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
        req_id: "init".to_owned(),
        client_request_id: "init-refresh".to_owned(),
        instance_id: None,
        refresh_models: Some(true),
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
    let grant = host.grant(&token).expect("token valid");
    let start = Instant::now();
    let caller = loop {
        match host.caller(&grant).await {
            Ok(caller) => break caller,
            Err(_) if start.elapsed() < Duration::from_secs(30) => {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            Err(err) => panic!("no active run: {err:?}"),
        }
    };
    (id, caller)
}

async fn resolve_request(
    host: &Host,
    thread_id: &ThreadId,
    request_id: &str,
    outcome: RequestOutcome,
) {
    host.command(ClientFrame::ResolveRequest {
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
    host.inner
        .store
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
            host.environment_settings_update(
                caller,
                EnvironmentSettingsUpdateArgs {
                    patch,
                    client_request_id: key.to_owned(),
                },
            )
            .await
        }
        "provider.set_enabled" => {
            host.provider_set_enabled(
                caller,
                ProviderSetEnabledArgs {
                    instance_id: "codex".to_owned(),
                    enabled: true,
                    client_request_id: key.to_owned(),
                },
            )
            .await
        }
        "provider.set_default" => {
            host.provider_set_default(
                caller,
                ProviderSetDefaultArgs {
                    instance_id: "codex".to_owned(),
                    model: Some("gpt-6.1-terra".to_owned()),
                    client_request_id: key.to_owned(),
                },
            )
            .await
        }
        "provider.check" => {
            host.provider_check(
                caller,
                ProviderCheckArgs {
                    instance_id: Some("codex".to_owned()),
                    refresh_models: Some(false),
                    client_request_id: key.to_owned(),
                },
            )
            .await
        }
        "machine.connect" => {
            host.machine_connect(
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
            host.machine_trust(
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
            host.machine_forget(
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
async fn all_seven_mutations_gate_outside_full_access_and_bypass_inside_full_access() {
    let paths = [
        "environment.settings_update",
        "provider.set_enabled",
        "provider.set_default",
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

        // 3. Inside full-access:
        //    - Non-trust control writes execute directly with zero approval popup.
        //    - `machine.trust` NEVER bypasses person approval even in full-access.
        let (full_id, full_caller) =
            start_person_run(&host, &codex, "full", RuntimeMode::FullAccess, &cwd).await;
        if path == "machine.trust" {
            let trust_req = needs_human_id(
                invoke_mutation(&host, &full_caller, path, "k-3").await,
                path,
            );
            assert!(trust_req.starts_with("grant_"), "{trust_req}");
            assert_eq!(
                opened_grant_requests(&host, &full_id),
                vec![trust_req.clone()]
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

#[tokio::test]
async fn machine_trust_always_requires_exact_binding_person_approval_and_isolated_scopes() {
    let probe = sample_probe(None, vec![sample_model("gpt-6.1-terra", Some(false))]);
    let (host, codex, dir) = make_host(probe).await;
    let cwd = dir.path().display().to_string();

    // 1. In full-access, machine.trust still opens an Accept/Decline-only approval card naming
    //    both penNodeId and deviceId, and does not execute TrustMachine until approved.
    let (full_id, full_caller) =
        start_person_run(&host, &codex, "full-trust", RuntimeMode::FullAccess, &cwd).await;
    let pen_a = VALID_PEN_NODE_ID;
    let pen_b = "bbbbbbbbbbbbbbbbbbbbbbbbbb";
    let dev_a = "remote-alpha";

    let req_a = needs_human_id(
        host.machine_trust(
            &full_caller,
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
        .inner
        .store
        .read_after(&full_id, 0)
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
    resolve_request(&host, &full_id, &req_a, RequestOutcome::Accept).await;
    assert_mutation_ran(
        "machine.trust",
        host.machine_trust(
            &full_caller,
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
        host.machine_trust(
            &full_caller,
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

    // 2. Outside full-access, "Always allow" (AcceptForSession) on settings.write MUST NOT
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
            host.environment_settings_update(
                &full_caller,
                EnvironmentSettingsUpdateArgs {
                    patch,
                    client_request_id: format!("deny-{key}"),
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
        host.environment_settings_update(
            &full_caller,
            EnvironmentSettingsUpdateArgs {
                patch: unknown_patch,
                client_request_id: "deny-unknown".to_owned(),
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
        host.environment_settings_update(
            &full_caller,
            EnvironmentSettingsUpdateArgs {
                patch: bad_type,
                client_request_id: "bad-type".to_owned(),
            },
        )
        .await,
    );
    assert_eq!(code, ErrorCode::InvalidRequest);
    assert_eq!(reason, "invalid_setting_value");
    assert!(!message.contains(secret_payload));

    // Empty patch is refused with InvalidRequest / empty_patch.
    let (code, reason, _) = err_parts(
        host.environment_settings_update(
            &full_caller,
            EnvironmentSettingsUpdateArgs {
                patch: Map::new(),
                client_request_id: "empty".to_owned(),
            },
        )
        .await,
    );
    assert_eq!(code, ErrorCode::InvalidRequest);
    assert_eq!(reason, "empty_patch");

    // Valid update inside full-access updates HostSettings.computer_use_enabled to false and reads back.
    assert!(host.inner.settings.get().computer_use_enabled);
    let mut ok_patch = Map::new();
    ok_patch.insert("computerUseEnabled".to_owned(), json!(false));
    let updated = ok_val(
        host.environment_settings_update(
            &full_caller,
            EnvironmentSettingsUpdateArgs {
                patch: ok_patch,
                client_request_id: "cua-off".to_owned(),
            },
        )
        .await,
    );
    assert_eq!(updated["updated"], json!(["computerUseEnabled"]));
    assert!(!host.inner.settings.get().computer_use_enabled);

    let read_back = ok_val(
        host.environment_settings_read(
            &full_caller,
            EnvironmentSettingsReadArgs {
                keys: Some(vec!["computerUseEnabled".to_owned()]),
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
    let _reg = host.inner.approval_values.register(live_secret).unwrap();
    host.inner
        .settings
        .update(|s| {
            s.thread_title_instructions =
                format!("Use Bearer {SAMPLE_TOKEN} and {live_secret} when naming threads");
        })
        .unwrap();

    let (auto_id, auto_caller) =
        start_person_run(&host, &codex, "auto-reads", RuntimeMode::Auto, &cwd).await;

    // 1. environment.settings_read works directly without approval popup.
    let read = ok_val(
        host.environment_settings_read(
            &auto_caller,
            EnvironmentSettingsReadArgs {
                keys: Some(vec![
                    "mcpServers".to_owned(),
                    "threadTitleInstructions".to_owned(),
                ]),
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
        host.machine_status(&auto_caller, MachineStatusArgs { node_id: None })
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
        host.machine_status(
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
        host.provider_set_enabled(
            &caller,
            ProviderSetEnabledArgs {
                instance_id: "1bad!".to_owned(),
                enabled: false,
                client_request_id: "p-bad".to_owned(),
            },
        )
        .await,
    );
    assert_eq!(code, ErrorCode::InvalidRequest);
    assert_eq!(reason, "invalid_instance_id");

    let (code, reason, _) = err_parts(
        host.provider_set_enabled(
            &caller,
            ProviderSetEnabledArgs {
                instance_id: "does-not-exist".to_owned(),
                enabled: false,
                client_request_id: "p-missing".to_owned(),
            },
        )
        .await,
    );
    assert_eq!(code, ErrorCode::NotFound);
    assert_eq!(reason, "provider_not_found");

    let disabled = ok_val(
        host.provider_set_enabled(
            &caller,
            ProviderSetEnabledArgs {
                instance_id: "codex".to_owned(),
                enabled: false,
                client_request_id: "p-off".to_owned(),
            },
        )
        .await,
    );
    assert_eq!(disabled["enabled"], false);
    assert!(
        !host
            .inner
            .providers
            .current()
            .unwrap()
            .iter()
            .find(|p| p.instance_id.as_str() == "codex")
            .unwrap()
            .enabled
    );

    // provider.set_default omits model -> picks first non-legacy ("current-v2") and re-enables codex.
    let set_def = ok_val(
        host.provider_set_default(
            &caller,
            ProviderSetDefaultArgs {
                instance_id: "codex".to_owned(),
                model: None,
                client_request_id: "p-def".to_owned(),
            },
        )
        .await,
    );
    assert_eq!(set_def["instanceId"], "codex");
    assert_eq!(set_def["model"], "current-v2");
    assert_eq!(
        host.inner
            .settings
            .get()
            .text_generation_model_selection
            .model,
        "current-v2"
    );
    assert!(
        host.inner
            .providers
            .current()
            .unwrap()
            .iter()
            .find(|p| p.instance_id.as_str() == "codex")
            .unwrap()
            .enabled
    );

    // provider.check returns redacted probe message.
    let checked = ok_val(
        host.provider_check(
            &caller,
            ProviderCheckArgs {
                instance_id: Some("codex".to_owned()),
                refresh_models: Some(true),
                client_request_id: "p-check".to_owned(),
            },
        )
        .await,
    );
    let msg = checked["providers"][0]["message"].as_str().unwrap();
    assert!(!msg.contains(SAMPLE_TOKEN), "{msg}");
    assert!(msg.contains("[REDACTED]"), "{msg}");

    // machine.connect on local machine succeeds with interest; invalid interest / remote rejected.
    let connected = ok_val(
        host.machine_connect(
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
        host.machine_connect(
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
        host.machine_connect(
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
        host.machine_trust(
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
        host.machine_trust(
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
        host.machine_forget(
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
    assert_eq!(
        settings::parse_cli_value("computerUseEnabled", "1").unwrap(),
        json!(true)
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
        host.machine_status(&caller, MachineStatusArgs { node_id: None })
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
