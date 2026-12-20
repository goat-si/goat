//! Closed-schema `ClientFrame` conformance tests verified directly against `goat2_contracts::ClientFrame`.

use goat2_contracts::ClientFrame;
use serde_json::json;

use super::*;

fn assert_valid_client_frame(spec: &BotClientFrameSpec) -> ClientFrame {
    serde_json::from_str::<ClientFrame>(&spec.frame_json).unwrap_or_else(|err| {
        panic!(
            "emitted frame `{}` failed goat2_contracts::ClientFrame validation: {err}\njson={}",
            spec.method, spec.frame_json
        )
    })
}

#[test]
fn closed_schema_client_frames_validate_against_goat2_contracts() {
    let hub_machine = BotWireMachineRef {
        node_id: "550e8400-e29b-41d4-a716-446655440000".to_owned(),
        name: "Mac Studio".to_owned(),
    };
    let owner = BotWireExpectedPoolOwner {
        cluster_id: "cluster-1".to_owned(),
        generation: "3".to_owned(),
        roster_revision: "9".to_owned(),
        node_id: "550e8400-e29b-41d4-a716-446655440000".to_owned(),
    };

    // 1. bot_chat_tab (open, close, reopen)
    let open_tab = build_bot_chat_tab_frame(&BotChatTabFrameRequest {
        req_id: "r1".to_owned(),
        client_request_id: "c1".to_owned(),
        bot_id: "goat".to_owned(),
        action: BotChatTabOpRequest::Open {
            title: Some("Triage".to_owned()),
            model_selection: Some(json!({ "instanceId": "openai-1", "model": "gpt-5" })),
        },
        machine: Some(hub_machine.clone()),
        expected_pool_owner: Some(owner.clone()),
    })
    .expect("open tab");
    assert!(matches!(
        assert_valid_client_frame(&open_tab),
        ClientFrame::BotChatTab { .. }
    ));

    let close_tab = build_bot_chat_tab_frame(&BotChatTabFrameRequest {
        req_id: "r2".to_owned(),
        client_request_id: "c2".to_owned(),
        bot_id: "goat".to_owned(),
        action: BotChatTabOpRequest::Close {
            thread_id: "env-a::thr-tab-2".to_owned(),
            session_thread_id: Some("thr-main".to_owned()),
        },
        machine: None,
        expected_pool_owner: None,
    })
    .expect("close tab");
    assert!(matches!(
        assert_valid_client_frame(&close_tab),
        ClientFrame::BotChatTab { .. }
    ));

    let close_session_err = build_bot_chat_tab_frame(&BotChatTabFrameRequest {
        req_id: "r2b".to_owned(),
        client_request_id: "c2b".to_owned(),
        bot_id: "goat".to_owned(),
        action: BotChatTabOpRequest::Close {
            thread_id: "thr-main".to_owned(),
            session_thread_id: Some("thr-main".to_owned()),
        },
        machine: None,
        expected_pool_owner: None,
    });
    assert!(matches!(
        close_session_err,
        Err(BotSessionDomainError::CannotCloseSessionThread { .. })
    ));

    let reopen_tab = build_bot_chat_tab_frame(&BotChatTabFrameRequest {
        req_id: "r3".to_owned(),
        client_request_id: "c3".to_owned(),
        bot_id: "goat".to_owned(),
        action: BotChatTabOpRequest::Reopen { thread_id: None },
        machine: None,
        expected_pool_owner: None,
    })
    .expect("reopen tab");
    assert!(matches!(
        assert_valid_client_frame(&reopen_tab),
        ClientFrame::BotChatTab { .. }
    ));

    // 2. reset_bot_memory
    let reset_mem = build_reset_bot_memory_frame(&ResetBotMemoryFrameRequest {
        req_id: "r4".to_owned(),
        client_request_id: "c4".to_owned(),
        bot_id: "goat".to_owned(),
        machine: Some(hub_machine.clone()),
        expected_pool_owner: Some(owner),
    })
    .expect("reset_bot_memory");
    assert!(matches!(
        assert_valid_client_frame(&reset_mem),
        ClientFrame::ResetBotMemory { .. }
    ));

    // 3. clear_session
    let clear_sess = build_clear_session_frame(&ClearSessionFrameRequest {
        req_id: "r5".to_owned(),
        client_request_id: "c5".to_owned(),
        thread_id: "env-a::thr-main".to_owned(),
        reason: Some("bot_session_reset".to_owned()),
        machine: Some(hub_machine.clone()),
    })
    .expect("clear_session");
    assert!(matches!(
        assert_valid_client_frame(&clear_sess),
        ClientFrame::ClearSession { .. }
    ));

    // 4. routine list / create / update / toggle / delete / run
    let list_st = build_list_scheduled_tasks_frame(&ListScheduledTasksFrameRequest {
        req_id: "r6".to_owned(),
        client_request_id: "c6".to_owned(),
        project_id: Some("proj-1".to_owned()),
    })
    .expect("list_scheduled_tasks");
    assert!(matches!(
        assert_valid_client_frame(&list_st),
        ClientFrame::ListScheduledTasks { .. }
    ));

    let create_st = build_create_scheduled_task_frame(&CreateScheduledTaskFrameRequest {
        req_id: "r7".to_owned(),
        client_request_id: "c7".to_owned(),
        project_id: Some("proj-1".to_owned()),
        title: Some("Daily standup".to_owned()),
        prompt: "Review active PRs".to_owned(),
        schedule: ScheduleCreateInput::FixedTime {
            time_of_day: "09:30".to_owned(),
            weekdays: Some(vec![1, 2, 3, 4, 5]),
        },
        notification_policy: Some("important_updates".to_owned()),
        enabled: Some(true),
        bound_thread_id: Some("thr-main".to_owned()),
        fresh_session: Some(false),
        gate_script: Some("git status -s".to_owned()),
        gate_timeout_ms: Some(5_000),
    })
    .expect("create_scheduled_task");
    assert!(matches!(
        assert_valid_client_frame(&create_st),
        ClientFrame::CreateScheduledTask { .. }
    ));

    let update_st = build_update_scheduled_task_frame(&UpdateScheduledTaskFrameRequest {
        req_id: "r8".to_owned(),
        client_request_id: "c8".to_owned(),
        scheduled_task_id: "st-1".to_owned(),
        title: Some("Updated standup".to_owned()),
        prompt: None,
        schedule: Some(ScheduleCreateInput::Interval { every_ms: 120_000 }),
        notification_policy: Some("failed_runs_only".to_owned()),
        enabled: Some(false),
        bound_thread_id: Some(None),
        fresh_session: Some(true),
        gate_script: Some(None),
        gate_timeout_ms: Some(None),
    })
    .expect("update_scheduled_task");
    assert!(matches!(
        assert_valid_client_frame(&update_st),
        ClientFrame::UpdateScheduledTask { .. }
    ));

    let toggle_st = build_toggle_scheduled_task_frame(&ToggleScheduledTaskFrameRequest {
        req_id: "r9".to_owned(),
        client_request_id: "c9".to_owned(),
        scheduled_task_id: "st-1".to_owned(),
        enabled: true,
    })
    .expect("toggle_scheduled_task");
    assert!(matches!(
        assert_valid_client_frame(&toggle_st),
        ClientFrame::UpdateScheduledTask { .. }
    ));

    let delete_st = build_delete_scheduled_task_frame(&DeleteScheduledTaskFrameRequest {
        req_id: "r10".to_owned(),
        client_request_id: "c10".to_owned(),
        scheduled_task_id: "st-1".to_owned(),
    })
    .expect("delete_scheduled_task");
    assert!(matches!(
        assert_valid_client_frame(&delete_st),
        ClientFrame::DeleteScheduledTask { .. }
    ));

    let run_st = build_run_scheduled_task_frame(&RunScheduledTaskFrameRequest {
        req_id: "r11".to_owned(),
        client_request_id: "c11".to_owned(),
        scheduled_task_id: "st-1".to_owned(),
    })
    .expect("run_scheduled_task");
    assert!(matches!(
        assert_valid_client_frame(&run_st),
        ClientFrame::RunScheduledTask { .. }
    ));

    // 5. approval respond
    let approve = build_respond_approval_frame(&ApprovalRespondRequest {
        req_id: "r12".to_owned(),
        client_request_id: "c12".to_owned(),
        thread_id: "env-a::thr-main".to_owned(),
        request_id: "req-1".to_owned(),
        decision: ApprovalDecision::AcceptForSession,
        machine: Some(hub_machine),
        text: None,
        option_id: None,
        answers: None,
    })
    .expect("resolve_request");
    assert!(matches!(
        assert_valid_client_frame(&approve),
        ClientFrame::ResolveRequest { .. }
    ));

    // Negative validation checks
    assert!(
        build_create_scheduled_task_frame(&CreateScheduledTaskFrameRequest {
            req_id: "r13".to_owned(),
            client_request_id: "c13".to_owned(),
            project_id: None,
            title: None,
            prompt: "hi".to_owned(),
            schedule: ScheduleCreateInput::Interval { every_ms: 1_000 },
            notification_policy: None,
            enabled: None,
            bound_thread_id: None,
            fresh_session: None,
            gate_script: None,
            gate_timeout_ms: None,
        })
        .is_err()
    );

    assert!(
        build_respond_approval_frame(&ApprovalRespondRequest {
            req_id: "r14".to_owned(),
            client_request_id: "c14".to_owned(),
            thread_id: "thr-main".to_owned(),
            request_id: "req-1".to_owned(),
            decision: ApprovalDecision::Decided,
            machine: None,
            text: None,
            option_id: None,
            answers: None,
        })
        .is_err()
    );

    // Stray expectedPoolOwner without machine must be refused locally.
    assert!(
        build_reset_bot_memory_frame(&ResetBotMemoryFrameRequest {
            req_id: "r15".to_owned(),
            client_request_id: "c15".to_owned(),
            bot_id: "goat".to_owned(),
            machine: None,
            expected_pool_owner: Some(BotWireExpectedPoolOwner {
                cluster_id: "cluster-1".to_owned(),
                generation: "1".to_owned(),
                roster_revision: "1".to_owned(),
                node_id: "550e8400-e29b-41d4-a716-446655440000".to_owned(),
            }),
        })
        .is_err()
    );

    // Webhook & AppEvent routine schedules also validate against goat2_contracts::ClientFrame.
    let webhook_st = build_create_scheduled_task_frame(&CreateScheduledTaskFrameRequest {
        req_id: "r16".to_owned(),
        client_request_id: "c16".to_owned(),
        project_id: None,
        title: Some("Deploy hook".to_owned()),
        prompt: "Inspect deployment payload".to_owned(),
        schedule: ScheduleCreateInput::Webhook,
        notification_policy: None,
        enabled: None,
        bound_thread_id: None,
        fresh_session: None,
        gate_script: None,
        gate_timeout_ms: None,
    })
    .expect("webhook schedule");
    assert!(matches!(
        assert_valid_client_frame(&webhook_st),
        ClientFrame::CreateScheduledTask { .. }
    ));

    let app_event_st = build_create_scheduled_task_frame(&CreateScheduledTaskFrameRequest {
        req_id: "r17".to_owned(),
        client_request_id: "c17".to_owned(),
        project_id: None,
        title: Some("PR hook".to_owned()),
        prompt: "Review PR event".to_owned(),
        schedule: ScheduleCreateInput::AppEvent {
            provider: "github".to_owned(),
            connection_id: "conn-gh-1".to_owned(),
            account_id: None,
            event_type: "pull_request".to_owned(),
            coalesce_window_seconds: Some(30),
            same_conversation: true,
        },
        notification_policy: Some("all_runs".to_owned()),
        enabled: Some(true),
        bound_thread_id: None,
        fresh_session: None,
        gate_script: None,
        gate_timeout_ms: None,
    })
    .expect("app_event schedule");
    assert!(matches!(
        assert_valid_client_frame(&app_event_st),
        ClientFrame::CreateScheduledTask { .. }
    ));

    // P1-1: JSON deserialization of UpdateScheduledTaskFrameRequest preserves explicit `null`
    // vs omitted keys for boundThreadId, gateScript, and gateTimeoutMs.
    let explicit_null_req: BotClientFrameRequest = serde_json::from_value(json!({
        "kind": "update_scheduled_task",
        "reqId": "r18",
        "clientRequestId": "c18",
        "scheduledTaskId": "st-1",
        "boundThreadId": null,
        "gateScript": null,
        "gateTimeoutMs": null
    }))
    .expect("deserialize explicit null");
    let explicit_null_spec = build_bot_client_frame(&explicit_null_req).expect("build null patch");
    let explicit_val: serde_json::Value =
        serde_json::from_str(&explicit_null_spec.frame_json).expect("parse frame");
    assert_eq!(
        explicit_val.get("boundThreadId"),
        Some(&serde_json::Value::Null)
    );
    assert_eq!(
        explicit_val.get("gateScript"),
        Some(&serde_json::Value::Null)
    );
    assert_eq!(
        explicit_val.get("gateTimeoutMs"),
        Some(&serde_json::Value::Null)
    );
    assert!(matches!(
        assert_valid_client_frame(&explicit_null_spec),
        ClientFrame::UpdateScheduledTask {
            bound_thread_id: Some(None),
            gate_script: Some(None),
            gate_timeout_ms: Some(None),
            ..
        }
    ));

    let omitted_req: BotClientFrameRequest = serde_json::from_value(json!({
        "kind": "update_scheduled_task",
        "reqId": "r19",
        "clientRequestId": "c19",
        "scheduledTaskId": "st-1",
        "enabled": true
    }))
    .expect("deserialize omitted");
    let omitted_spec = build_bot_client_frame(&omitted_req).expect("build omitted patch");
    let omitted_val: serde_json::Value =
        serde_json::from_str(&omitted_spec.frame_json).expect("parse frame");
    assert!(omitted_val.get("boundThreadId").is_none());
    assert!(omitted_val.get("gateScript").is_none());
    assert!(omitted_val.get("gateTimeoutMs").is_none());
}
