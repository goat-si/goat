//! Plan inheritance and the Plan sender rule on a whole host through the MCP router and the host
//! (moved out of the facade's src: the goat2-host-src-lines ratchet only shrinks while PART_HOT splits it).

use goat2_host_testkit as _;

use std::sync::Arc;

use goat2_contracts::{ClientFrame, ModelSelection, RuntimeMode, ThreadId};
use goat2_host::api::{ErrorCode, SurfaceResult, WsHost};
use goat2_host_core::mcp::extra_dispatch::test_support::*;
use serde_json::json;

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
    let service = goat2_host::mcp::Service::for_test(Arc::new(host.clone()));
    let breaker = goat2_host::mcp::circuit_breaker::McpCircuitBreaker::new(
        goat2_host::mcp::circuit_breaker::CircuitBreakerConfig::default(),
    )
    .unwrap();
    let grant = goat2_host::api::McpGrant {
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
    // Clearing model options keeps the inherited Plan mode for a delegated task and a launch.
    for (path, args) in [
        (
            "task.create",
            json!({"task": "clear model options", "target": {"options": []}, "clientRequestId": "plan-clear-task"}),
        ),
        (
            "thread.launch",
            json!({"title": "clear options", "modelSelection": {"instanceId": "codex", "model": "other-model", "options": []}, "clientRequestId": "plan-clear-launch"}),
        ),
    ] {
        let result = service.call(&breaker, grant.clone(), path, args).await;
        let SurfaceResult::Ok { value, .. } = result else {
            panic!("{path}: {result:?}")
        };
        let id = value["childThreadId"]
            .as_str()
            .or_else(|| value["started"]["childThreadId"].as_str())
            .or_else(|| value["threadId"].as_str())
            .unwrap();
        let card = host.store().card(&ThreadId::new(id)).unwrap();
        assert_eq!(
            card.engine.interaction_mode,
            Some(goat2_contracts::ProviderInteractionMode::Plan),
            "{path}"
        );
        let options = card.engine.model_selection.options.as_ref();
        assert!(options.is_some_and(Vec::is_empty), "{path}: {options:?}");
    }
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
    let default_grant = goat2_host::api::McpGrant {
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
    let auto_grant = goat2_host::api::McpGrant {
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

/// A Plan thread never hands instructions to a thread outside Plan, even when the call gets past
/// the router's Plan fence: the target checks the sender's effective mode while it admits the
/// message (GOAT 1 resolveInteractionMode on thread.send, OrchestratorMcpService.ts:3427).
#[tokio::test]
async fn plan_sender_cannot_instruct_threads_outside_plan_at_admission() {
    use goat2_contracts::{LogEvent, ProviderInteractionMode};
    use goat2_host::api::{McpHost, ThreadSendArgs};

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
        .thread_start(
            &sender_caller,
            goat2_host::api::thread_start_input("old child"),
        )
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
