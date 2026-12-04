//! The extra_dispatch tests that call the MCP router (goat2-host-mcp's `Service` and its circuit breaker)
//! on a whole host. The rest of the module's tests are goat2-host-core's; these stay in the facade, declared
//! as `mcp::extra_dispatch::tests` so they keep their names (PART_HOT Wave 2 W2-core).

use std::sync::Arc;

use goat2_contracts::{ClientFrame, ModelSelection, RuntimeMode, ThreadId};
use serde_json::json;

use crate::api::{ErrorCode, SurfaceResult, WsHost};
use goat2_host_core::mcp::extra_dispatch::test_support::*;

#[tokio::test]
async fn html_preview_registered_route_captures_png_when_browser_configured() {
    if std::env::var_os("GOAT2_TEST_CHROME").is_none() {
        eprintln!("skipping registered preview: GOAT2_TEST_CHROME is unset");
        return;
    }
    let (host, codex, dir) = make_host().await;
    let cwd = dir.path().display().to_string();
    let (tid, caller) = start_thread_with_mode(
        &host,
        &codex,
        "html-preview-real",
        &cwd,
        RuntimeMode::FullAccess,
    )
    .await;
    let service = crate::mcp::Service::for_test(Arc::new(host.clone()));
    let breaker = crate::mcp::circuit_breaker::McpCircuitBreaker::new(
        crate::mcp::circuit_breaker::CircuitBreakerConfig::default(),
    )
    .unwrap();
    let grant = crate::api::McpGrant {
        thread_id: tid,
        process_generation: caller.process_generation,
        host_generation: 1,
        screen_capable: true,
        driver_kind: Some("codex".to_owned()),
        provider_instance_id: Some("codex".to_owned()),
        code_mode_setting: goat2_contracts::ProviderCodeMode::Auto,
        client: None,
    };
    let result = service.call(&breaker, grant, "html.preview", json!({"width":320,"html":"<!doctype html><style>html,body{height:400px;margin:0}h1{margin:0}</style><h1>HTML preview</h1><script>console.log('preview ok')</script>"})).await;
    match result {
        SurfaceResult::Ok { value, images, .. } => {
            assert_eq!(value["width"], 320);
            assert_eq!(value["contentHeight"], 400);
            assert!(
                value["consoleMessages"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|entry| entry["text"] == "preview ok")
            );
            assert_eq!(images.len(), 1);
            assert_eq!(images[0].mime_type, "image/png");
            assert!(images[0].bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
            if let Some(path) = std::env::var_os("GOAT2_TEST_PREVIEW_OUT") {
                std::fs::write(path, &images[0].bytes).unwrap();
            }
        }
        other => panic!("registered preview failed: {other:?}"),
    }
}

#[tokio::test]
async fn plan_parent_without_legacy_options_delegates_plan_task() {
    let (host, codex, dir) = make_host_with_desk(None).await;
    codex.set_supports_plan_mode(true);
    let (tid, caller) = start_thread_with_options(
        &host,
        &codex,
        "plan-inheritance",
        &dir.path().display().to_string(),
        RuntimeMode::FullAccess,
        None,
        None,
    )
    .await;
    host.command(ClientFrame::ChangeThread {
        machine: None,
        req_id: "r".into(),
        client_request_id: "plan-inheritance-change".into(),
        thread_id: tid.clone(),
        model_selection: None,
        runtime_mode: None,
        interaction_mode: Some(goat2_contracts::ProviderInteractionMode::Plan),
        follow_up_mode: None,
    })
    .await
    .unwrap();
    let service = crate::mcp::Service::for_test(Arc::new(host.clone()));
    let breaker = crate::mcp::circuit_breaker::McpCircuitBreaker::new(
        crate::mcp::circuit_breaker::CircuitBreakerConfig::default(),
    )
    .unwrap();
    let grant = crate::api::McpGrant {
        thread_id: tid,
        process_generation: caller.process_generation,
        host_generation: 1,
        screen_capable: true,
        driver_kind: Some("codex".into()),
        provider_instance_id: Some("codex".into()),
        code_mode_setting: goat2_contracts::ProviderCodeMode::Auto,
        client: None,
    };
    let result = service
        .call(
            &breaker,
            grant.clone(),
            "task.create",
            json!({
                "task": "research", "mode": "async", "clientRequestId": "plan-inheritance-task"
            }),
        )
        .await;
    let SurfaceResult::Ok { value, .. } = result else {
        panic!("delegation failed: {result:?}")
    };
    let id = value["childThreadId"]
        .as_str()
        .or_else(|| value["started"]["childThreadId"].as_str())
        .unwrap();
    assert_eq!(
        host.store()
            .card(&ThreadId::new(id))
            .unwrap()
            .engine
            .interaction_mode,
        Some(goat2_contracts::ProviderInteractionMode::Plan)
    );
    let launched = service
        .call(
            &breaker,
            grant.clone(),
            "thread.launch",
            json!({
                "title": "plan launch", "clientRequestId": "plan-inheritance-launch"
            }),
        )
        .await;
    let SurfaceResult::Ok { value, .. } = launched else {
        panic!("launch failed: {launched:?}")
    };
    let launched_id = value["threadId"].as_str().unwrap();
    assert_eq!(
        host.store()
            .card(&ThreadId::new(launched_id))
            .unwrap()
            .engine
            .interaction_mode,
        Some(goat2_contracts::ProviderInteractionMode::Plan)
    );
    for (path, args) in [
        (
            "task.create",
            json!({"task":"escape", "interactionMode":"default", "clientRequestId":"plan-default-task"}),
        ),
        (
            "thread.launch",
            json!({"title":"escape", "interactionMode":"default", "clientRequestId":"plan-default-launch"}),
        ),
    ] {
        let result = service.call(&breaker, grant.clone(), path, args).await;
        assert!(
            matches!(result, SurfaceResult::Error { ref error }
            if error.code == ErrorCode::PermissionDenied && error.reason == "interaction_mode_escalation_denied"),
            "{path}: {result:?}"
        );
    }
    for (path, args) in [
        (
            "task.create",
            json!({"task":"remote", "host":"older-peer", "clientRequestId":"remote-plan-parent-task"}),
        ),
        (
            "thread.launch",
            json!({"title":"remote", "host":"older-peer", "clientRequestId":"remote-plan-parent-launch"}),
        ),
    ] {
        let result = service.call(&breaker, grant.clone(), path, args).await;
        assert!(
            matches!(result, SurfaceResult::Error { ref error }
            if error.code == ErrorCode::PermissionDenied && error.reason == "not_allowed"),
            "{path}: {result:?}"
        );
    }
    let (default_tid, default_caller) = start_thread_with_options(
        &host,
        &codex,
        "default-inheritance",
        &dir.path().display().to_string(),
        RuntimeMode::FullAccess,
        None,
        None,
    )
    .await;
    let default_grant = crate::api::McpGrant {
        thread_id: default_tid,
        process_generation: default_caller.process_generation,
        ..grant.clone()
    };
    for (mode, expected, suffix) in [
        (
            None,
            goat2_contracts::ProviderInteractionMode::Default,
            "default",
        ),
        (
            Some("inherit"),
            goat2_contracts::ProviderInteractionMode::Default,
            "inherit",
        ),
        (
            Some("plan"),
            goat2_contracts::ProviderInteractionMode::Plan,
            "plan",
        ),
    ] {
        let mut args =
            json!({"task":"research", "clientRequestId":format!("default-task-{suffix}")});
        if let Some(mode) = mode {
            args["interactionMode"] = json!(mode);
        }
        let result = service
            .call(&breaker, default_grant.clone(), "task.create", args)
            .await;
        let SurfaceResult::Ok { value, .. } = result else {
            panic!("task {suffix}: {result:?}")
        };
        let id = value["childThreadId"]
            .as_str()
            .or_else(|| value["started"]["childThreadId"].as_str())
            .unwrap();
        assert_eq!(
            host.store()
                .card(&ThreadId::new(id))
                .unwrap()
                .engine
                .interaction_mode,
            Some(expected.clone())
        );
        if mode == Some("inherit") {
            continue;
        }
        let mut args =
            json!({"title":"research", "clientRequestId":format!("default-launch-{suffix}")});
        if let Some(mode) = mode {
            args["interactionMode"] = json!(mode);
        }
        let result = service
            .call(&breaker, default_grant.clone(), "thread.launch", args)
            .await;
        let SurfaceResult::Ok { value, .. } = result else {
            panic!("launch {suffix}: {result:?}")
        };
        assert_eq!(
            host.store()
                .card(&ThreadId::new(value["threadId"].as_str().unwrap()))
                .unwrap()
                .engine
                .interaction_mode,
            Some(expected)
        );
    }
    host.command(ClientFrame::ChangeThread {
        machine: None,
        req_id: "r".into(),
        client_request_id: "default-with-plan-option".into(),
        thread_id: default_grant.thread_id.clone(),
        model_selection: Some(ModelSelection {
            instance_id: "codex".into(),
            model: "gpt-6.1-terra".into(),
            options: Some(vec![goat2_contracts::ProviderOptionSelection {
                id: "interactionMode".into(),
                value: goat2_contracts::ProviderOptionSelectionValue::Text("plan".into()),
            }]),
        }),
        runtime_mode: None,
        interaction_mode: Some(goat2_contracts::ProviderInteractionMode::Default),
        follow_up_mode: None,
    })
    .await
    .unwrap();
    let result = service
        .call(
            &breaker,
            default_grant.clone(),
            "task.create",
            json!({
                "task":"remain default", "clientRequestId":"default-no-inference"
            }),
        )
        .await;
    let SurfaceResult::Ok { value, .. } = result else {
        panic!("default task: {result:?}")
    };
    let id = value["childThreadId"]
        .as_str()
        .or_else(|| value["started"]["childThreadId"].as_str())
        .unwrap();
    assert_eq!(
        host.store()
            .card(&ThreadId::new(id))
            .unwrap()
            .engine
            .interaction_mode,
        Some(goat2_contracts::ProviderInteractionMode::Default)
    );
    let (auto_tid, auto_caller) = start_thread_with_options(
        &host,
        &codex,
        "auto-remote",
        &dir.path().display().to_string(),
        RuntimeMode::Auto,
        None,
        None,
    )
    .await;
    let auto_grant = crate::api::McpGrant {
        thread_id: auto_tid,
        process_generation: auto_caller.process_generation,
        ..grant.clone()
    };
    let remote = service
        .call(
            &breaker,
            auto_grant.clone(),
            "task.create",
            json!({
                "task":"remote", "host":"peer", "clientRequestId":"remote-auto-refused"
            }),
        )
        .await;
    assert!(
        matches!(remote, SurfaceResult::Error { ref error }
        if error.code == ErrorCode::PermissionDenied && error.reason == "not_allowed"),
        "{remote:?}"
    );
    let remote_launch = service
        .call(
            &breaker,
            auto_grant,
            "thread.launch",
            json!({
                "title":"remote", "host":"peer", "clientRequestId":"remote-auto-launch-refused"
            }),
        )
        .await;
    assert!(
        matches!(remote_launch, SurfaceResult::Error { ref error }
        if error.code == ErrorCode::PermissionDenied && error.reason == "not_allowed"),
        "{remote_launch:?}"
    );
    codex.set_supports_plan_mode(false);
    for (path, args) in [
        (
            "task.create",
            json!({"task":"unsupported", "interactionMode":"plan", "clientRequestId":"unsupported-task"}),
        ),
        (
            "thread.launch",
            json!({"title":"unsupported", "interactionMode":"plan", "clientRequestId":"unsupported-launch"}),
        ),
    ] {
        let result = service
            .call(&breaker, default_grant.clone(), path, args)
            .await;
        assert!(
            matches!(result, SurfaceResult::Error { ref error }
            if error.code == ErrorCode::PermissionDenied && error.reason == "not_allowed" && error.message.contains("codex")),
            "{path}: {result:?}"
        );
    }
}

#[tokio::test]
async fn plan_mode_blocks_mcp_dispatch_writes_terminal_screen_and_child_escalation() {
    let (host, codex, dir) = make_host_with_desk(None).await;
    codex.set_supports_plan_mode(true);
    let cwd = dir.path().display().to_string();

    // Start in Default so a non-Plan child predates the parent's change to Plan.
    let (plan_tid, plan_caller) = start_thread_with_options(
        &host,
        &codex,
        "plan-common-dispatch",
        &cwd,
        RuntimeMode::FullAccess,
        None,
        None,
    )
    .await;
    // Also create a normal (non-Plan) sibling thread as a send/merge target.
    let (non_plan_tid, _non_plan_caller) = start_thread_with_mode(
        &host,
        &codex,
        "normal-target",
        &cwd,
        RuntimeMode::FullAccess,
    )
    .await;
    // And a pre-existing non-Plan child thread owned by `plan_tid` to test `thread.fork`
    // refusal when forking a non-Plan thread from a Plan caller.
    let (non_plan_child_tid, _non_plan_child_caller) = start_thread_with_parent_and_mode(
        &host,
        &codex,
        "legacy-non-plan-child",
        &cwd,
        Some(plan_tid.clone()),
        "legacy child",
        RuntimeMode::FullAccess,
    )
    .await;

    let non_plan_child = host.store().card(&non_plan_child_tid).unwrap();
    assert!(!crate::core::is_plan_mode_card(&non_plan_child));
    host.command(ClientFrame::ChangeThread {
        machine: None,
        req_id: "r".into(),
        client_request_id: "legacy-parent-plan".into(),
        thread_id: plan_tid.clone(),
        model_selection: Some(ModelSelection {
            instance_id: "codex".into(),
            model: "gpt-6.1-terra".into(),
            options: Some(vec![goat2_contracts::ProviderOptionSelection {
                id: "interactionMode".into(),
                value: goat2_contracts::ProviderOptionSelectionValue::Text("plan".into()),
            }]),
        }),
        runtime_mode: None,
        interaction_mode: Some(goat2_contracts::ProviderInteractionMode::Plan),
        follow_up_mode: None,
    })
    .await
    .unwrap();
    assert!(host.is_thread_in_plan_mode(&plan_tid));

    let service = crate::mcp::Service::for_test(Arc::new(host.clone()));
    let breaker = crate::mcp::circuit_breaker::McpCircuitBreaker::new(
        crate::mcp::circuit_breaker::CircuitBreakerConfig::default(),
    )
    .expect("breaker");
    let grant = crate::api::McpGrant {
        thread_id: plan_tid.clone(),
        process_generation: plan_caller.process_generation,
        host_generation: 1,
        screen_capable: true,
        driver_kind: Some("codex".to_owned()),
        provider_instance_id: Some("codex".to_owned()),
        code_mode_setting: goat2_contracts::ProviderCodeMode::Auto,
        client: None,
    };

    // 1) Common MCP dispatch (`Service::call`) refuses terminal, screen.run (screen.tab()),
    //    workspace/worktree writes, thread.send, thread.merge_back, html.render,
    //    bot.notes_change, pull_request.link, and computer_use.request in Plan+FullAccess.
    let blocked_calls: Vec<(&str, serde_json::Value)> = vec![
        (
            "terminal.open",
            json!({ "clientRequestId": "plan-term-open-1" }),
        ),
        (
            "terminal.write",
            json!({
                "handle": "fake-terminal-handle",
                "data": "rm -rf /\n",
                "clientRequestId": "plan-term-write-1"
            }),
        ),
        (
            "screen.run",
            json!({ "code": "await screen.tab().observe();" }),
        ),
        (
            "workspace.write",
            json!({
                "path": "escape.txt",
                "contents": "bad",
                "expectedVersion": null,
                "clientRequestId": "plan-ws-write-1"
            }),
        ),
        (
            "worktree.handoff",
            json!({
                "branch": "plan-escape-branch",
                "clientRequestId": "plan-wt-handoff-1"
            }),
        ),
        (
            "thread.send",
            json!({
                "threadId": non_plan_tid.as_str(),
                "message": "do write for me",
                "clientRequestId": "plan-send-1"
            }),
        ),
        (
            "thread.merge_back",
            json!({
                "targetThreadId": non_plan_tid.as_str(),
                "sourcePoint": { "type": "latest_stable" },
                "clientRequestId": "plan-merge-1"
            }),
        ),
        (
            "html.render",
            json!({ "html": "<p>hi</p>", "title": "t", "height": 200 }),
        ),
        ("html.preview", json!({"html": "<p>hello</p>"})),
        (
            "bot.notes_change",
            json!({
                "note": "note",
                "clientRequestId": "plan-notes-1"
            }),
        ),
        (
            "pull_request.link",
            json!({ "url": "https://github.com/org/repo/pull/1" }),
        ),
        (
            "computer_use.request",
            json!({ "purpose": "click", "apps": ["com.apple.calculator"] }),
        ),
    ];

    for (path, args) in blocked_calls {
        let res = service.call(&breaker, grant.clone(), path, args).await;
        assert!(
            matches!(
                res,
                SurfaceResult::Error { ref error }
                    if error.code == ErrorCode::PermissionDenied
                        && error.reason == "plan_mode_read_only"
            ),
            "Service::call({path}) in Plan+FullAccess must return plan_mode_read_only, got {res:?}"
        );
    }

    // Defense-in-depth: direct terminal operate authorization also refuses Plan mode.
    let term_auth =
        crate::api::McpHost::authorize_terminal_operate(&host, &plan_caller, "terminal.open", None)
            .await;
    assert!(
        matches!(
            term_auth,
            Err(SurfaceResult::Error { ref error })
                if error.code == ErrorCode::PermissionDenied
                    && error.reason == "plan_mode_read_only"
        ),
        "authorize_operate must refuse Plan mode, got {term_auth:?}"
    );

    // 2) Read-only `provider.list` succeeds in Plan mode and accurately reports `"plan"`.
    let providers = service
        .call(&breaker, grant.clone(), "provider.list", json!({}))
        .await;
    let other_model = match providers {
        SurfaceResult::Ok { value, .. } => {
            assert_eq!(value["interactionMode"], json!("plan"));
            value["providers"]
                .as_array()
                .and_then(|arr| arr.iter().find(|p| p["providerInstanceId"] == "codex"))
                .and_then(|p| p["models"].as_array())
                .and_then(|models| {
                    models
                        .iter()
                        .filter_map(|m| m["id"].as_str())
                        .find(|id| *id != "gpt-6.1-terra")
                        .map(str::to_owned)
                })
                .unwrap_or_else(|| "gpt-6.1-terra".to_owned())
        }
        other => panic!("provider.list must succeed in Plan mode, got {other:?}"),
    };

    // 3) Clearing model options does not change the inherited interaction mode.
    let clear_opts = service
        .call(
            &breaker,
            grant.clone(),
            "task.create",
            json!({
                "task": "clear model options",
                "target": { "options": [] },
                "clientRequestId": "plan-esc-clear-1"
            }),
        )
        .await;
    let SurfaceResult::Ok { value, .. } = clear_opts else {
        panic!("clear options: {clear_opts:?}")
    };
    let id = value["childThreadId"]
        .as_str()
        .or_else(|| value["started"]["childThreadId"].as_str())
        .unwrap();
    let card = host.store().card(&ThreadId::new(id)).unwrap();
    assert_eq!(
        card.engine.interaction_mode,
        Some(goat2_contracts::ProviderInteractionMode::Plan)
    );
    assert!(
        card.engine
            .model_selection
            .options
            .as_ref()
            .is_some_and(Vec::is_empty)
    );

    //    - Overriding interactionMode to "default" is refused with `interaction_mode_escalation_denied`.
    let override_default = service
        .call(
            &breaker,
            grant.clone(),
            "task.create",
            json!({
                "task": "escape plan via default option",
                "target": { "options": [{ "id": "interactionMode", "value": "default" }] },
                "clientRequestId": "plan-esc-default-1"
            }),
        )
        .await;
    assert!(
        matches!(
            override_default,
            SurfaceResult::Error { ref error }
                if error.code == ErrorCode::PermissionDenied
                    && error.reason == "interaction_mode_escalation_denied"
        ),
        "task.create overriding interactionMode=default must fail with interaction_mode_escalation_denied, got {override_default:?}"
    );

    //    - Worktree isolation is refused with `plan_mode_read_only`.
    let worktree_task = service
        .call(
            &breaker,
            grant.clone(),
            "task.create",
            json!({
                "task": "make a worktree in plan mode",
                "isolation": "worktree",
                "clientRequestId": "plan-esc-wt-1"
            }),
        )
        .await;
    assert!(
        matches!(
            worktree_task,
            SurfaceResult::Error { ref error }
                if error.code == ErrorCode::PermissionDenied
                    && error.reason == "plan_mode_read_only"
        ),
        "task.create with isolation=worktree in Plan must fail with plan_mode_read_only, got {worktree_task:?}"
    );

    //    - Switching to a different model still carries Plan mode onto the child card.
    let diff_model = service
        .call(
            &breaker,
            grant.clone(),
            "task.create",
            json!({
                "task": "research with another model",
                "target": { "model": other_model },
                "mode": "async",
                "clientRequestId": "plan-keep-other-model-1"
            }),
        )
        .await;
    let child_id = match diff_model {
        SurfaceResult::Ok { value, .. } => value["childThreadId"]
            .as_str()
            .or_else(|| value["started"]["childThreadId"].as_str())
            .unwrap_or_else(|| panic!("expected childThreadId in {value}"))
            .to_owned(),
        other => {
            panic!("task.create with another model should stay in Plan mode, got {other:?}")
        }
    };
    let child_card = host
        .store()
        .card(&ThreadId::new(child_id))
        .expect("child card");
    assert!(
        crate::core::is_plan_mode_card(&child_card),
        "child spawned on different model from Plan parent MUST remain in Plan mode: {:?}",
        child_card.engine
    );

    // 4) `thread.launch` also retains Plan when options are cleared.
    let launch_escape = service
        .call(
            &breaker,
            grant.clone(),
            "thread.launch",
            json!({
                "title": "Clear options",
                "modelSelection": { "instanceId": "codex", "model": "other-model", "options": [] },
                "clientRequestId": "plan-launch-esc-1"
            }),
        )
        .await;
    let SurfaceResult::Ok { value, .. } = launch_escape else {
        panic!("clear options launch: {launch_escape:?}")
    };
    let card = host
        .store()
        .card(&ThreadId::new(value["threadId"].as_str().unwrap()))
        .unwrap();
    assert_eq!(
        card.engine.interaction_mode,
        Some(goat2_contracts::ProviderInteractionMode::Plan)
    );
    assert!(
        card.engine
            .model_selection
            .options
            .as_ref()
            .is_some_and(Vec::is_empty)
    );

    //    - Worktree strategy is refused with `plan_mode_read_only`.
    let launch_wt = service
        .call(
            &breaker,
            grant.clone(),
            "thread.launch",
            json!({
                "title": "Worktree Launch",
                "workspaceStrategy": { "type": "worktree", "baseRef": "HEAD" },
                "clientRequestId": "plan-launch-wt-1"
            }),
        )
        .await;
    assert!(
        matches!(
            launch_wt,
            SurfaceResult::Error { ref error }
                if error.code == ErrorCode::PermissionDenied
                    && error.reason == "plan_mode_read_only"
        ),
        "thread.launch with worktree in Plan must fail with plan_mode_read_only, got {launch_wt:?}"
    );

    // 5) `thread.fork` escalation prevention:
    //    - Forking with worktree workspace is refused with `plan_mode_read_only`.
    let fork_wt = service
        .call(
            &breaker,
            grant.clone(),
            "thread.fork",
            json!({
                "sourcePoint": { "type": "latest_stable" },
                "workspace": { "type": "worktree" },
                "clientRequestId": "plan-fork-wt-1"
            }),
        )
        .await;
    assert!(
        matches!(
            fork_wt,
            SurfaceResult::Error { ref error }
                if error.code == ErrorCode::PermissionDenied
                    && error.reason == "plan_mode_read_only"
        ),
        "thread.fork with worktree in Plan must fail with plan_mode_read_only, got {fork_wt:?}"
    );

    //    - Forking a non-Plan owned child thread from a Plan caller is refused with
    //      `interaction_mode_escalation_denied`.
    let fork_non_plan = service
        .call(
            &breaker,
            grant.clone(),
            "thread.fork",
            json!({
                "threadId": non_plan_child_tid.as_str(),
                "sourcePoint": { "type": "latest_stable" },
                "clientRequestId": "plan-fork-non-plan-1"
            }),
        )
        .await;
    assert!(
        matches!(
            fork_non_plan,
            SurfaceResult::Error { ref error }
                if error.code == ErrorCode::PermissionDenied
                    && error.reason == "interaction_mode_escalation_denied"
        ),
        "thread.fork of non-Plan thread from Plan caller must fail with interaction_mode_escalation_denied, got {fork_non_plan:?}"
    );
}

/// A Plan thread never hands instructions to a thread outside Plan, even when the call gets past
/// the router's Plan fence: the target checks the sender's effective mode while it admits the
/// message (GOAT 1 resolveInteractionMode on thread.send, OrchestratorMcpService.ts:3427).
#[tokio::test]
async fn plan_sender_cannot_instruct_threads_outside_plan_at_admission() {
    use crate::api::{McpHost, ThreadSendArgs};
    use goat2_contracts::{LogEvent, ProviderInteractionMode};

    let (host, codex, dir) = make_host_with_desk(None).await;
    codex.set_supports_plan_mode(true);
    let cwd = dir.path().display().to_string();
    let start = |key: &'static str| {
        start_thread_with_options(
            &host,
            &codex,
            key,
            &cwd,
            RuntimeMode::FullAccess,
            None,
            None,
        )
    };
    let (sender, sender_caller) = start("plan-sender").await;
    let (target, _) = start("default-target").await;
    let (plan_target, _) = start("plan-target").await;
    // A child the sender started while it was still Default stays Default.
    let started = host
        .thread_start(&sender_caller, crate::api::thread_start_input("old child"))
        .await;
    let SurfaceResult::Ok { value, .. } = started else {
        panic!("child start: {started:?}")
    };
    let child = ThreadId::new(
        value["childThreadId"]
            .as_str()
            .or_else(|| value["started"]["childThreadId"].as_str())
            .unwrap(),
    );
    let set_mode = |thread_id: &ThreadId, mode: ProviderInteractionMode, key: &str| {
        host.command(ClientFrame::ChangeThread {
            machine: None,
            req_id: "r".into(),
            client_request_id: key.into(),
            thread_id: thread_id.clone(),
            model_selection: None,
            runtime_mode: None,
            interaction_mode: Some(mode),
            follow_up_mode: None,
        })
    };
    set_mode(&sender, ProviderInteractionMode::Plan, "sender-plan")
        .await
        .unwrap();
    set_mode(&plan_target, ProviderInteractionMode::Plan, "target-plan")
        .await
        .unwrap();
    assert!(host.is_thread_in_plan_mode(&sender));
    assert!(!host.is_thread_in_plan_mode(&child));

    let send = |thread_id: &ThreadId, key: &str| ThreadSendArgs {
        thread_id: thread_id.clone(),
        host: None,
        text: format!("write the file ({key})"),
        mode: None,
        client_request_id: Some(key.into()),
    };
    let accepted = |thread_id: &ThreadId, key: &str| {
        host.store()
            .read_after(thread_id, 0)
            .unwrap()
            .iter()
            .any(|line| matches!(&line.event, LogEvent::InputAccepted(input) if input.text.contains(key)))
    };
    let refused = |result: &SurfaceResult| {
        matches!(result, SurfaceResult::Error { error }
            if error.code == ErrorCode::PermissionDenied
                && error.reason == "interaction_mode_escalation_denied")
    };
    for (thread_id, key) in [(&target, "to-default-foreign"), (&child, "to-old-child")] {
        let result = host.thread_send(&sender_caller, send(thread_id, key)).await;
        assert!(refused(&result), "{key}: {result:?}");
        assert!(!accepted(thread_id, key), "{key} reached the target's log");
    }
    // A Plan target takes the message.
    let result = host
        .thread_send(&sender_caller, send(&plan_target, "to-plan"))
        .await;
    assert!(matches!(result, SurfaceResult::Ok { .. }), "{result:?}");
    assert!(accepted(&plan_target, "to-plan"));
    // The same target refuses once it has left Plan.
    set_mode(
        &plan_target,
        ProviderInteractionMode::Default,
        "target-default",
    )
    .await
    .unwrap();
    let result = host
        .thread_send(&sender_caller, send(&plan_target, "after-leaving-plan"))
        .await;
    assert!(refused(&result), "{result:?}");
    assert!(!accepted(&plan_target, "after-leaving-plan"));
    host.shutdown().await;
}
