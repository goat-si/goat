//! Tests for the paired-phone frame authorization policy (phone_policy.rs).

use goat2_contracts::{ProactiveAction, ProactiveBotSettings, ProactiveSourceKind};

use super::*;

fn proactive_frame(action: ProactiveAction) -> ClientFrame {
    ClientFrame::ProactiveAction {
        req_id: "req-1".into(),
        client_request_id: "cid-1".into(),
        action: Box::new(action),
    }
}

#[test]
fn proactive_read_actions_require_orchestration_read() {
    let frames = [
        proactive_frame(ProactiveAction::GetStatus),
        proactive_frame(ProactiveAction::ListBriefings { limit: Some(10) }),
        proactive_frame(ProactiveAction::ListAudit { limit: Some(20) }),
    ];
    for frame in &frames {
        assert_eq!(
            phone_frame_policy(frame),
            PhoneFramePolicy::Scope("orchestration:read")
        );
        assert!(phone_frame_allowed_for_scopes(
            frame,
            &["orchestration:read"]
        ));
        assert!(!phone_frame_allowed_for_scopes(frame, &["settings:write"]));
        assert!(phone_frame_allowed(frame));
    }
}

#[test]
fn proactive_operational_actions_require_orchestration_operate() {
    let frames = [
        proactive_frame(ProactiveAction::RunNow {
            force_include_recent: Some(false),
        }),
        proactive_frame(ProactiveAction::DismissBriefing {
            briefing_id: "brf_1".into(),
        }),
        proactive_frame(ProactiveAction::MarkBriefingRead {
            briefing_id: "brf_1".into(),
        }),
        proactive_frame(ProactiveAction::SnoozeItem {
            cause_key: "thread_needs_you:t1:abc".into(),
            until_ms: 1_900_000_000_000,
        }),
        proactive_frame(ProactiveAction::MuteSource {
            kind: ProactiveSourceKind::Github,
            source_id: "goat-si/goat".into(),
            muted: true,
        }),
        proactive_frame(ProactiveAction::DiscardDraft {
            draft_id: "drf_1".into(),
        }),
    ];
    for frame in &frames {
        assert_eq!(
            phone_frame_policy(frame),
            PhoneFramePolicy::Scope("orchestration:operate")
        );
        assert!(phone_frame_allowed_for_scopes(
            frame,
            &["orchestration:operate"]
        ));
        assert!(!phone_frame_allowed_for_scopes(
            frame,
            &["orchestration:read"]
        ));
        assert!(phone_frame_allowed(frame));
    }
}

#[test]
fn proactive_privileged_actions_and_settings_require_settings_write() {
    let privileged = [
        proactive_frame(ProactiveAction::PrepareDraftSend {
            draft_id: "drf_1".into(),
        }),
        proactive_frame(ProactiveAction::SendDraft {
            draft_id: "drf_1".into(),
            approval_nonce: "nonce".into(),
            expected_channel_id: "C123".into(),
            expected_thread_ts: Some("1700.1".into()),
            text: "Confirmed reply".into(),
            approved_text_sha256: "abc".into(),
        }),
        proactive_frame(ProactiveAction::UpdateDiscordToken {
            token: Some("secret".into()),
        }),
        proactive_frame(ProactiveAction::AddWatch {
            terms: Vec::new(),
            url: Some("https://example.com/feed".into()),
            channels: Vec::new(),
            expires_at_ms: None,
        }),
        proactive_frame(ProactiveAction::RemoveWatch {
            watch_id: "watch_1".into(),
        }),
    ];
    let without_settings_write = ["orchestration:read", "orchestration:operate"];
    for frame in &privileged {
        assert_eq!(
            phone_frame_policy(frame),
            PhoneFramePolicy::Scope("settings:write")
        );
        assert!(!phone_frame_allowed_for_scopes(
            frame,
            &without_settings_write
        ));
        assert!(phone_frame_allowed_for_scopes(frame, &["settings:write"]));
        assert!(phone_frame_allowed(frame));
    }

    // Local `UpdateSettings { proactive_bot: Some(_) }` requires `settings:write`.
    let local_update: ClientFrame = serde_json::from_value(serde_json::json!({
        "type": "update_settings",
        "reqId": "req-s1",
        "clientRequestId": "cid-s1",
        "proactiveBot": ProactiveBotSettings::default(),
    }))
    .expect("decode local proactiveBot update_settings");
    assert_eq!(
        phone_frame_policy(&local_update),
        PhoneFramePolicy::Scope("settings:write")
    );
    assert!(!phone_frame_allowed_for_scopes(
        &local_update,
        &without_settings_write
    ));
    assert!(phone_frame_allowed_for_scopes(
        &local_update,
        &["settings:write"]
    ));
    assert!(phone_frame_allowed(&local_update));

    // Remote-machine `UpdateSettings { proactive_bot: Some(_), machine: Some(_) }` is desktop-only.
    let remote_update: ClientFrame = serde_json::from_value(serde_json::json!({
        "type": "update_settings",
        "reqId": "req-s2",
        "clientRequestId": "cid-s2",
        "proactiveBot": ProactiveBotSettings::default(),
        "machine": { "nodeId": "peer-device-1", "name": "Peer Mac" },
    }))
    .expect("decode remote proactiveBot update_settings");
    assert_eq!(
        phone_frame_policy(&remote_update),
        PhoneFramePolicy::LocalUiOnly
    );
    assert!(!phone_frame_allowed(&remote_update));
}

/// goat-si/goat#6330: a paired phone stars models with settings:write; the stars never carry another
/// host setting along, and another machine's list stays desktop-only.
#[test]
fn model_favorites_are_a_phone_setting_under_settings_write() {
    let decode = |extra: serde_json::Value| -> ClientFrame {
        let mut frame = serde_json::json!({
            "type": "update_settings",
            "reqId": "req-f",
            "clientRequestId": "cid-f",
            "setModelFavorites": [{ "provider": "codex", "model": "gpt-6-luna", "favorite": true }],
        });
        frame
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        serde_json::from_value(frame).expect("decode setModelFavorites update_settings")
    };
    let stars = decode(serde_json::json!({}));
    assert_eq!(
        phone_frame_policy(&stars),
        PhoneFramePolicy::Scope("settings:write")
    );
    assert!(phone_frame_allowed_for_scopes(&stars, &["settings:write"]));
    assert!(!phone_frame_allowed_for_scopes(
        &stars,
        &["orchestration:read", "orchestration:operate"]
    ));
    for extra in [
        serde_json::json!({ "providerOrder": ["codex"] }),
        serde_json::json!({ "computerUseEnabled": false }),
        serde_json::json!({ "machine": { "nodeId": "peer-device-1", "name": "Peer Mac" } }),
    ] {
        assert_eq!(
            phone_frame_policy(&decode(extra.clone())),
            PhoneFramePolicy::LocalUiOnly,
            "{extra}"
        );
    }
}

#[test]
fn codex_hooks_phone_policy_blocks_remote_pivot_and_mutations() {
    let local_list: ClientFrame = serde_json::from_value(serde_json::json!({
        "type": "codex_hooks",
        "reqId": "req-ch1",
        "clientRequestId": "cid-ch1",
        "request": { "op": "list", "instanceId": "codex" },
    }))
    .expect("decode local codex_hooks list");
    assert_eq!(
        phone_frame_policy(&local_list),
        PhoneFramePolicy::Scope("orchestration:read")
    );
    assert!(phone_frame_allowed_for_scopes(
        &local_list,
        &["orchestration:read"]
    ));
    assert!(!phone_frame_allowed_for_scopes::<&str>(&local_list, &[]));

    let remote_list: ClientFrame = serde_json::from_value(serde_json::json!({
        "type": "codex_hooks",
        "reqId": "req-ch2",
        "clientRequestId": "cid-ch2",
        "request": { "op": "list", "instanceId": "codex" },
        "machine": { "nodeId": "peer-device-1", "name": "Peer Mac" },
    }))
    .expect("decode remote codex_hooks list");
    assert_eq!(
        phone_frame_policy(&remote_list),
        PhoneFramePolicy::LocalUiOnly
    );
    assert!(!phone_frame_allowed(&remote_list));

    let local_update: ClientFrame = serde_json::from_value(serde_json::json!({
        "type": "codex_hooks",
        "reqId": "req-ch3",
        "clientRequestId": "cid-ch3",
        "request": {
            "op": "update",
            "instanceId": "codex",
            "updates": [{ "hookId": "codex_hook_0123456789abcdef0123456789abcdef", "trustedHash": "abc/def" }]
        },
    }))
    .expect("decode local codex_hooks update");
    assert_eq!(
        phone_frame_policy(&local_update),
        PhoneFramePolicy::LocalUiOnly
    );
    assert!(!phone_frame_allowed(&local_update));

    let local_cwd_list: ClientFrame = serde_json::from_value(serde_json::json!({
        "type": "codex_hooks",
        "reqId": "req-ch4",
        "clientRequestId": "cid-ch4",
        "request": { "op": "list", "cwd": "/Users/owner/secret-repo" },
    }))
    .expect("decode local codex_hooks list with cwd");
    assert_eq!(
        phone_frame_policy(&local_cwd_list),
        PhoneFramePolicy::LocalUiOnly
    );
    assert!(!phone_frame_allowed(&local_cwd_list));
}

#[test]
fn persistence_controls_require_operate_on_the_owning_host() {
    for action in ["pause", "resume"] {
        let frame: ClientFrame = serde_json::from_value(serde_json::json!({
            "type": "persistence_control", "reqId": "request", "clientRequestId": "key",
            "threadId": "thread", "expectedRunId": "run", "action": action,
        }))
        .unwrap();
        assert!(phone_frame_allowed_for_scopes(
            &frame,
            &["orchestration:operate"]
        ));
        assert!(!phone_frame_allowed_for_scopes(
            &frame,
            &["orchestration:read"]
        ));
        assert!(!temporary_web_frame_allowed(&frame));
    }
}

/// B-08: a phone may read a bot's API status and audit; every key or owner-grant change stays on
/// this computer, for standard and temporary sessions alike.
#[test]
fn bot_api_reads_need_orchestration_read_and_writes_stay_local() {
    use goat2_contracts::bot_api::BotApiOp as Op;
    let bot = || goat2_contracts::BotId::new("bot_1");
    let frame = |request| ClientFrame::BotApi {
        req_id: "req-1".into(),
        client_request_id: "cid-1".into(),
        request,
    };
    for read in [
        Op::Status { bot_id: bot() },
        Op::ListAttempts { bot_id: bot() },
    ] {
        let read = frame(read);
        assert_eq!(
            phone_frame_policy(&read),
            PhoneFramePolicy::Scope("orchestration:read")
        );
        assert!(phone_frame_allowed(&read));
    }
    for write in [
        Op::Enable { bot_id: bot() },
        Op::RotateKey { bot_id: bot() },
        Op::Disable { bot_id: bot() },
        Op::SetActsAsOwner {
            bot_id: bot(),
            acts_as_owner: true,
        },
        Op::SetActsAsOwner {
            bot_id: bot(),
            acts_as_owner: false,
        },
    ] {
        let write = frame(write);
        assert_eq!(phone_frame_policy(&write), PhoneFramePolicy::LocalUiOnly);
        assert!(!phone_frame_allowed(&write));
        assert!(!temporary_web_frame_allowed(&write));
        assert!(!phone_frame_allowed_for_scopes(
            &write,
            &[
                "orchestration:read",
                "orchestration:operate",
                "settings:write"
            ]
        ));
    }
}

#[test]
fn gate_script_waits_and_team_routines_stay_local_ui_only_on_phone_sockets() {
    for payload in [
        serde_json::json!({
            "type": "update_scheduled_task",
            "reqId": "r1",
            "clientRequestId": "c1",
            "scheduledTaskId": "sched_1",
            "enabled": true,
            "gateScript": "exit 0",
        }),
        serde_json::json!({
            "type": "update_scheduled_task",
            "reqId": "r2",
            "clientRequestId": "c2",
            "scheduledTaskId": "sched_1",
            "enabled": true,
            "gateTimeoutMs": 5000,
        }),
        serde_json::json!({
            "type": "list_bot_waits",
            "reqId": "r3",
            "clientRequestId": "c3",
            "botId": "goat",
        }),
        serde_json::json!({
            "type": "cancel_bot_wait",
            "reqId": "r4",
            "clientRequestId": "c4",
            "waitId": "wait_1",
        }),
        serde_json::json!({
            "type": "list_team_routines",
            "reqId": "r5",
            "clientRequestId": "c5",
        }),
    ] {
        let frame: ClientFrame = serde_json::from_value(payload).expect("decode frame");
        assert_eq!(phone_frame_policy(&frame), PhoneFramePolicy::LocalUiOnly);
        assert!(!phone_frame_allowed(&frame));
    }
}

#[test]
fn nonlocal_scheduled_task_responses_strip_gate_script_and_timeout() {
    let routine_canary = "ROUTINE_GATE_CANARY_9918";
    let step_canary = "STEP_GATE_CANARY_7742";
    let inline_json_prompt = format!(
        "goat-team-routine/v1\n{{\"id\":\"ops\",\"name\":\"Ops\",\"gateScript\":\"{routine_canary}\",\"schedule\":{{\"type\":\"interval\",\"everyMs\":600000}},\"steps\":[{{\"id\":\"s1\",\"prompt\":\"check\",\"gateScript\":\"{step_canary}\"}}]}}"
    );
    let inline_toml_prompt = format!(
        "goat-team-routine/v1\nid = \"ops-toml\"\ngateScript = \"{routine_canary}\"\n[[steps]]\nid = \"s1\"\ngateScript = \"{step_canary}\"\n"
    );
    let base_task = |id: &str, prompt: String| goat2_contracts::ScheduledTaskView {
        routine_mode: None,
        scheduled_task_id: id.into(),
        title: "Gated routine".into(),
        prompt,
        enabled: true,
        project_id: "default".into(),
        bound_thread_id: None,
        fresh_session: false,
        schedule: goat2_contracts::ScheduledTaskSchedule::Interval { every_ms: 600_000 },
        notification_policy: goat2_contracts::ScheduledTaskNotificationPolicy::AllRuns,
        next_run_at: None,
        last_run_status: goat2_contracts::ScheduledTaskLastRunStatus::Never,
        last_run: None,
        recent_runs: Vec::new(),
        recent_runs_incomplete: false,
        last_run_error: None,
        run_count: 0,
        last_run_at: None,
        webhook_url: Some("https://hooks.example.com/v1/hooks/PUBLIC_ADDRESS_CANARY_9917".into()),
        webhook_url_unavailable_reason: None,
        webhook_signature: None,
        webhook_signature_secret_ref: None,
        gate_script: Some("TOP_LEVEL_GATE_CANARY_1122".into()),
        gate_timeout_ms: Some(15_000),
        webhook_auth: Some("url_token".into()),
        webhook_path: Some("/v1/hooks/sched_gate/WEBHOOK_TOKEN_CANARY_5531".into()),
        capture_mode: Some(false),
        starts_at: None,
        expires_at: None,
        semantic_filter: None,
        delivery_mode: None,
        post_template: None,
        previous_secret_grace_until: None,
        public_route_active: None,
        public_route_status: None,
    };
    let task_json = base_task("sched_gate_1", inline_json_prompt);
    let task_toml = base_task("sched_gate_2", inline_toml_prompt);
    let mut value = goat2_contracts::CommandValue {
        scheduled_tasks: Some(vec![task_json.clone(), task_toml]),
        scheduled_task: Some(Box::new(task_json.clone())),
        scheduled_task_run: Some(Box::new(goat2_contracts::ScheduledTaskRunResult {
            scheduled_task_id: "sched_gate_1".into(),
            firing_id: "fire_1".into(),
            thread_id: "t1".into(),
            link: None,
            run_id: None,
            dispatch_status: "accepted".into(),
            task: task_json,
        })),
        ..goat2_contracts::CommandValue::default()
    };

    goat2_host_ports::scheduled_tasks::edit::strip_nonlocal_scheduled_task_fields(&mut value);

    for task in value.scheduled_tasks.as_ref().unwrap() {
        assert_eq!(task.gate_script, None);
        assert_eq!(task.gate_timeout_ms, None);
        assert!(!task.prompt.contains("goat-team-routine/v1"));
    }
    let single = value.scheduled_task.as_deref().unwrap();
    assert_eq!(single.gate_script, None);
    assert!(
        !serde_json::to_string(&value)
            .unwrap()
            .contains("PUBLIC_ADDRESS_CANARY_9917")
    );
    assert_eq!(single.gate_timeout_ms, None);
    let run_task = &value.scheduled_task_run.as_deref().unwrap().task;
    assert_eq!(run_task.gate_script, None);
    assert_eq!(run_task.gate_timeout_ms, None);

    let serialized = serde_json::to_string(&value).expect("serialize stripped response");
    assert!(!serialized.contains("TOP_LEVEL_GATE_CANARY_1122"));
    assert!(
        !serialized.contains("WEBHOOK_TOKEN_CANARY_5531"),
        "a webhook routine's URL token never reaches a phone or temporary web socket"
    );
    assert!(!serialized.contains(routine_canary));
    assert!(!serialized.contains(step_canary));
}

/// W2-B09: routine create, edit, delete and webhook rotation need an owner-lineage phone holding
/// orchestration:operate and settings:write; pause/resume keeps operate alone; gate scripts stay
/// local-UI only; a temporary web session never passes, whatever scopes it would hold.
#[test]
fn routine_writes_need_an_owner_phone_with_operate_and_settings_write() {
    use goat2_contracts::PhoneTrustLevel::{Owner, TemporaryWeb};
    let both = ["orchestration:operate", "settings:write"];
    let operate_only = ["orchestration:operate"];
    let id = || "sched_1".to_owned();
    let create = |gate_script: Option<String>, gate_timeout_ms: Option<u32>| {
        ClientFrame::CreateScheduledTask {
            req_id: "r".into(),
            client_request_id: "c".into(),
            project_id: None,
            title: None,
            prompt: "p".into(),
            schedule: goat2_contracts::ScheduledTaskSchedule::Interval { every_ms: 60_000 },
            notification_policy: None,
            enabled: None,
            bound_thread_id: None,
            fresh_session: None,
            gate_script,
            gate_timeout_ms,
            machine: None,
            expires_at: None,
        }
    };
    let update = |title: Option<String>,
                  enabled: Option<bool>,
                  bound: Option<Option<String>>,
                  gate_script: Option<Option<String>>| {
        ClientFrame::UpdateScheduledTask {
            req_id: "r".into(),
            client_request_id: "c".into(),
            scheduled_task_id: id(),
            title,
            prompt: None,
            schedule: None,
            notification_policy: None,
            enabled,
            bound_thread_id: bound,
            fresh_session: None,
            gate_script,
            gate_timeout_ms: None,
            machine: None,
            expires_at: None,
        }
    };
    let writes = [
        create(None, None),
        update(Some("t".into()), None, None, None),
        ClientFrame::DeleteScheduledTask {
            req_id: "r".into(),
            client_request_id: "c".into(),
            scheduled_task_id: id(),
            machine: None,
        },
        ClientFrame::RotateScheduledTaskWebhookToken {
            req_id: "r".into(),
            client_request_id: "c".into(),
            scheduled_task_id: id(),
            grace_period_seconds: None,
        },
    ];
    for frame in &writes {
        assert_eq!(
            phone_frame_policy(frame),
            PhoneFramePolicy::OwnerScopes(ROUTINE_WRITE_SCOPES),
            "{frame:?}"
        );
        assert!(
            phone_frame_allowed_for_grant(frame, Owner, &both),
            "{frame:?}"
        );
        assert!(
            !phone_frame_allowed_for_grant(frame, Owner, &operate_only),
            "{frame:?}"
        );
        assert!(
            !phone_frame_allowed_for_grant(frame, TemporaryWeb, &both),
            "{frame:?}"
        );
        assert!(!temporary_web_frame_allowed(frame), "{frame:?}");
        assert!(
            phone_frame_allowed(frame),
            "standard owner scopes: {frame:?}"
        );
    }
    let pause = update(None, Some(false), None, None);
    assert_eq!(
        phone_frame_policy(&pause),
        PhoneFramePolicy::Scope("orchestration:operate")
    );
    assert!(phone_frame_allowed_for_grant(&pause, Owner, &operate_only));
    for frame in [
        create(Some("echo hi".into()), None),
        create(None, Some(1_000)),
        update(None, None, None, Some(Some("echo hi".into()))),
        update(None, None, None, Some(None)),
        update(None, Some(true), None, Some(None)),
        update(None, None, Some(None), None),
    ] {
        assert_eq!(
            phone_frame_policy(&frame),
            PhoneFramePolicy::LocalUiOnly,
            "{frame:?}"
        );
        assert!(
            !phone_frame_allowed_for_grant(&frame, Owner, &both),
            "{frame:?}"
        );
    }
}

/// Review r1 P1-1/P1-2/P1-5: a team-routine prompt (it acquires full access and runs nested gates)
/// and the phone's redaction placeholder for one stay local-UI only, and the phone-bound redaction
/// also covers a webhook rotation's task.
#[test]
fn phone_routine_writes_never_carry_team_routines_and_rotation_replies_are_redacted() {
    use goat2_contracts::PhoneTrustLevel::Owner;
    let both = ["orchestration:operate", "settings:write"];
    let placeholder = goat2_host_ports::scheduled_tasks::edit::TEAM_ROUTINE_REDACTED_PROMPT;
    for prompt in [
        "goat-team-routine/v1\n{\"id\":\"ops\",\"steps\":[]}".to_owned(),
        "team-routine:ops".to_owned(),
        placeholder.to_owned(),
        format!("  {placeholder}  "),
    ] {
        let create = ClientFrame::CreateScheduledTask {
            req_id: "r".into(),
            client_request_id: "c".into(),
            project_id: None,
            title: None,
            prompt: prompt.clone(),
            schedule: goat2_contracts::ScheduledTaskSchedule::Interval { every_ms: 60_000 },
            notification_policy: None,
            enabled: None,
            bound_thread_id: None,
            fresh_session: None,
            gate_script: None,
            gate_timeout_ms: None,
            machine: None,
            expires_at: None,
        };
        let update = ClientFrame::UpdateScheduledTask {
            req_id: "r".into(),
            client_request_id: "c".into(),
            scheduled_task_id: "sched_1".into(),
            title: Some("Renamed".into()),
            prompt: Some(prompt.clone()),
            schedule: None,
            notification_policy: None,
            enabled: None,
            bound_thread_id: None,
            fresh_session: None,
            gate_script: None,
            gate_timeout_ms: None,
            machine: None,
            expires_at: None,
        };
        for frame in [create, update] {
            assert_eq!(
                phone_frame_policy(&frame),
                PhoneFramePolicy::LocalUiOnly,
                "{prompt}"
            );
            assert!(
                !phone_frame_allowed_for_grant(&frame, Owner, &both),
                "{prompt}"
            );
        }
    }

    let task = goat2_contracts::ScheduledTaskView {
        routine_mode: None,
        scheduled_task_id: "sched_hook".into(),
        title: "Hook".into(),
        prompt: "goat-team-routine/v1\n{\"gateScript\":\"ROTATION_GATE_CANARY_5531\"}".into(),
        enabled: true,
        project_id: "default".into(),
        bound_thread_id: None,
        fresh_session: false,
        schedule: goat2_contracts::ScheduledTaskSchedule::Interval { every_ms: 600_000 },
        notification_policy: goat2_contracts::ScheduledTaskNotificationPolicy::AllRuns,
        next_run_at: None,
        last_run_status: goat2_contracts::ScheduledTaskLastRunStatus::Never,
        last_run: None,
        recent_runs: Vec::new(),
        recent_runs_incomplete: false,
        last_run_error: None,
        run_count: 0,
        last_run_at: None,
        webhook_url: Some("https://hooks.example.com/v1/hooks/PUBLIC_ADDRESS_CANARY_9917".into()),
        webhook_url_unavailable_reason: None,
        webhook_signature: Some("set".into()),
        webhook_signature_secret_ref: None,
        gate_script: Some("ROTATION_TOP_GATE_CANARY_8810".into()),
        gate_timeout_ms: Some(5_000),
        webhook_auth: Some("hmac".into()),
        webhook_path: Some("/v1/hooks/sched_hook/ROTATION_TOKEN_CANARY_7741".into()),
        capture_mode: Some(false),
        starts_at: None,
        expires_at: None,
        semantic_filter: None,
        delivery_mode: None,
        post_template: None,
        previous_secret_grace_until: None,
        public_route_active: None,
        public_route_status: None,
    };
    let mut value = goat2_contracts::CommandValue {
        scheduled_task_webhook_rotation: Some(Box::new(
            goat2_contracts::RotateWebhookTokenResult {
                task,
                webhook_secret_once: None,
                secret_already_revealed: true,
                grace_until: None,
            },
        )),
        ..goat2_contracts::CommandValue::default()
    };
    goat2_host_ports::scheduled_tasks::edit::strip_nonlocal_scheduled_task_fields(&mut value);
    let serialized = serde_json::to_string(&value).unwrap();
    assert!(!serialized.contains("ROTATION_GATE_CANARY_5531"));
    assert!(!serialized.contains("ROTATION_TOP_GATE_CANARY_8810"));
    // The rotated task's ingress path carries its URL token: never to a phone (#6383).
    assert!(!serialized.contains("ROTATION_TOKEN_CANARY_7741"));
    let rotated = &value
        .scheduled_task_webhook_rotation
        .as_deref()
        .unwrap()
        .task;
    assert_eq!(rotated.prompt, placeholder);
    assert_eq!(rotated.gate_timeout_ms, None);
}

/// Review r2 P1-1: binding or unbinding an existing routine's thread from a phone stays local-UI.
#[test]
fn phone_routine_binding_changes_stay_local_ui() {
    use goat2_contracts::PhoneTrustLevel::Owner;
    let both = ["orchestration:operate", "settings:write"];
    for bound in [Some(Some("thr_other".to_owned())), Some(None)] {
        let frame = ClientFrame::UpdateScheduledTask {
            req_id: "r".into(),
            client_request_id: "c".into(),
            scheduled_task_id: "sched_gated".into(),
            title: None,
            prompt: None,
            schedule: None,
            notification_policy: None,
            enabled: None,
            bound_thread_id: bound.clone(),
            fresh_session: None,
            gate_script: None,
            gate_timeout_ms: None,
            machine: None,
            expires_at: None,
        };
        assert_eq!(
            phone_frame_policy(&frame),
            PhoneFramePolicy::LocalUiOnly,
            "{bound:?}"
        );
        assert!(!phone_frame_allowed_for_grant(&frame, Owner, &both));
    }
}

/// #6383 integration: webhook routines ship on the host (W1-A), so the phone boundary itself
/// refuses a webhook schedule on create or update, with or without a signature, its secret or a
/// secretRef; other phone routine writes keep the owner scopes.
#[test]
fn phone_routine_writes_never_carry_a_webhook_schedule() {
    use goat2_contracts::PhoneTrustLevel::Owner;
    let both = ["orchestration:operate", "settings:write"];
    let webhooks = [
        serde_json::json!({ "type": "webhook" }),
        serde_json::json!({ "type": "webhook", "signature": { "header": "x-sig", "secretRef": "host-secret" } }),
        serde_json::json!({ "type": "webhook", "signature": { "header": "x-sig", "secret": "plain" } }),
    ];
    for schedule in webhooks {
        let create: ClientFrame = serde_json::from_value(serde_json::json!({
            "type": "create_scheduled_task", "reqId": "r", "clientRequestId": "c",
            "prompt": "p", "schedule": schedule.clone()
        }))
        .expect("decode create");
        let update: ClientFrame = serde_json::from_value(serde_json::json!({
            "type": "update_scheduled_task", "reqId": "r", "clientRequestId": "c",
            "scheduledTaskId": "sched_1", "schedule": schedule.clone()
        }))
        .expect("decode update");
        for frame in [create, update] {
            assert_eq!(
                phone_frame_policy(&frame),
                PhoneFramePolicy::LocalUiOnly,
                "{schedule}"
            );
            assert!(
                !phone_frame_allowed_for_grant(&frame, Owner, &both),
                "{schedule}"
            );
        }
    }
    let interval: ClientFrame = serde_json::from_value(serde_json::json!({
        "type": "update_scheduled_task", "reqId": "r", "clientRequestId": "c",
        "scheduledTaskId": "sched_1", "schedule": { "type": "interval", "everyMs": 60_000 }
    }))
    .expect("decode interval update");
    assert_eq!(
        phone_frame_policy(&interval),
        PhoneFramePolicy::OwnerScopes(ROUTINE_WRITE_SCOPES)
    );
}

#[test]
fn phone_routine_writes_keep_mcp_and_thread_event_triggers_local_ui_only() {
    use goat2_contracts::PhoneTrustLevel::Owner;
    let both = ["orchestration:operate", "settings:write"];
    let schedules = [
        serde_json::json!({
            "type": "mcp_event",
            "server": "github",
            "eventKind": "resources_updated"
        }),
        serde_json::json!({
            "type": "thread_event",
            "eventKind": "thread.completed"
        }),
    ];
    for schedule in schedules {
        let create: ClientFrame = serde_json::from_value(serde_json::json!({
            "type": "create_scheduled_task", "reqId": "r", "clientRequestId": "c",
            "prompt": "p", "schedule": schedule.clone()
        }))
        .expect("decode create");
        let update: ClientFrame = serde_json::from_value(serde_json::json!({
            "type": "update_scheduled_task", "reqId": "r", "clientRequestId": "c",
            "scheduledTaskId": "sched_1", "schedule": schedule.clone()
        }))
        .expect("decode update");
        for frame in [create, update] {
            assert_eq!(
                phone_frame_policy(&frame),
                PhoneFramePolicy::LocalUiOnly,
                "{schedule}"
            );
            assert!(
                !phone_frame_allowed_for_grant(&frame, Owner, &both),
                "{schedule}"
            );
        }
    }
}

/// Which account pays for work is chosen at the machine: a phone may not change any account setting, alone or
/// beside a field it may change.
#[test]
fn account_settings_stay_on_the_local_ui() {
    for (key, value) in [
        (
            "driverDefaultAccounts",
            serde_json::json!({ "codex": "codex_work" }),
        ),
        (
            "providerAccountOrder",
            serde_json::json!({ "codex": ["codex_work"] }),
        ),
        (
            "pausedAccounts",
            serde_json::json!({ "codex": ["codex_work"] }),
        ),
        ("automaticAccountSwitching", serde_json::json!(false)),
        ("excludeApiKeysFromAutoSwitch", serde_json::json!(false)),
        ("codexAllowExtraCredits", serde_json::json!(true)),
        ("runningSessionSwitchPolicy", serde_json::json!("restart")),
        ("claudeOAuthUsageChecks", serde_json::json!(true)),
    ] {
        let mut raw = serde_json::json!({
            "type": "update_settings", "reqId": "r", "clientRequestId": "c", "promptSuggestions": true,
        });
        let allowed: ClientFrame = serde_json::from_value(raw.clone()).unwrap();
        assert!(phone_frame_allowed(&allowed));
        raw[key] = value;
        let frame: ClientFrame = serde_json::from_value(raw).unwrap();
        assert_eq!(
            phone_frame_policy(&frame),
            PhoneFramePolicy::LocalUiOnly,
            "{key}"
        );
        assert!(!phone_frame_allowed(&frame), "{key}");
    }
}

/// Rewind, branch switch and the restore preview from a phone, for a thread here and on another machine.
#[test]
fn branching_needs_an_owner_phone_and_files_need_the_filesystem_scopes() {
    use goat2_contracts::PhoneTrustLevel::{Owner, TemporaryWeb};
    let frame = |kind: &str, remote: bool, extra: serde_json::Value| -> ClientFrame {
        let mut frame = serde_json::json!({"type": kind, "reqId": "r", "threadId": "t"});
        let fields = frame.as_object_mut().unwrap();
        fields.extend(extra.as_object().unwrap().clone());
        if kind.ends_with("_branch") {
            fields.insert("clientRequestId".into(), "c".into());
            fields.insert("targetRunId".into(), "run".into());
        }
        if remote {
            fields.insert(
                "machine".into(),
                serde_json::json!({"nodeId": "hub", "name": "Hub"}),
            );
        }
        serde_json::from_value(frame).unwrap()
    };
    let hash = "a".repeat(64);
    let files = serde_json::json!({"restoreCheckpointTurn": 0, "expectedPlanHash": hash});
    let plan = |dry: bool| serde_json::json!({"checkpointId": "turn:0", "dryRun": dry, "expectedPlanHash": hash});
    let operate = "orchestration:operate";
    let none = serde_json::json!({});

    for (what, frame, owner_only, required) in [
        (
            "rewind here",
            frame("rewind_branch", false, none.clone()),
            false,
            vec![operate],
        ),
        (
            "switch here",
            frame("switch_branch", false, none.clone()),
            false,
            vec![operate],
        ),
        (
            "rewind there",
            frame("rewind_branch", true, none.clone()),
            true,
            vec![operate],
        ),
        (
            "switch there",
            frame("switch_branch", true, none),
            true,
            vec![operate],
        ),
        (
            "files here",
            frame("rewind_branch", false, files.clone()),
            true,
            vec![operate, "filesystem:write"],
        ),
        (
            "files there",
            frame("rewind_branch", true, files),
            true,
            vec![operate, "filesystem:write"],
        ),
        (
            "plan here",
            frame("checkpoint_restore", false, plan(true)),
            true,
            vec![operate, "filesystem:read"],
        ),
        (
            "plan there",
            frame("checkpoint_restore", true, plan(true)),
            true,
            vec![operate, "filesystem:read"],
        ),
    ] {
        assert!(
            phone_frame_allowed_for_grant(&frame, Owner, &required),
            "{what}"
        );
        assert!(phone_frame_allowed(&frame), "{what}: a standard pairing");
        assert!(
            !temporary_web_frame_allowed(&frame),
            "{what}: temporary web"
        );
        assert_eq!(
            phone_frame_allowed_for_grant(&frame, TemporaryWeb, &required),
            !owner_only,
            "{what}: only the owner's own phone"
        );
        for missing in &required {
            let rest: Vec<&str> = goat2_contracts::AUTH_STANDARD_CLIENT_SCOPES
                .iter()
                .copied()
                .filter(|scope| scope != missing)
                .collect();
            assert!(
                !phone_frame_allowed_for_grant(&frame, Owner, &rest),
                "{what} without {missing}"
            );
        }
    }
    for remote in [false, true] {
        for denied in [
            frame("checkpoint_restore", remote, plan(false)),
            frame(
                "checkpoint_redo",
                remote,
                serde_json::json!({"redoId": "b".repeat(40)}),
            ),
        ] {
            assert_eq!(phone_frame_policy(&denied), PhoneFramePolicy::LocalUiOnly);
        }
    }
}

/// The phone apps show where captures hide secrets; only the computer's own window changes it.
#[test]
fn a_phone_cannot_change_where_captures_hide_secrets() {
    for extra in [
        serde_json::json!({}),
        serde_json::json!({"promptSuggestions": true}),
    ] {
        let mut update = serde_json::json!({
            "type": "update_settings", "reqId": "r", "clientRequestId": "c",
            "browserCaptureRedaction": "off",
        });
        update
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        let update: ClientFrame = serde_json::from_value(update).unwrap();
        assert_eq!(phone_frame_policy(&update), PhoneFramePolicy::LocalUiOnly);
        assert!(!phone_frame_allowed(&update));
        assert!(!temporary_web_frame_allowed(&update));
    }
}

/// A phone reaches every computer itself: no routine frame of a phone goes through this host to another one.
#[test]
fn routine_frames_for_another_computer_stay_local_ui() {
    use goat2_contracts::PhoneTrustLevel::Owner;
    let schedule = serde_json::json!({"type": "interval", "everyMs": 3_600_000});
    for fields in [
        serde_json::json!({"type": "list_scheduled_tasks"}),
        serde_json::json!({"type": "create_scheduled_task", "prompt": "x", "schedule": schedule}),
        serde_json::json!({"type": "update_scheduled_task", "scheduledTaskId": "s", "enabled": false}),
        serde_json::json!({"type": "delete_scheduled_task", "scheduledTaskId": "s"}),
        serde_json::json!({"type": "run_scheduled_task", "scheduledTaskId": "s"}),
        serde_json::json!({"type": "test_gate_script", "scheduledTaskId": "s"}),
        serde_json::json!({"type": "list_webhook_deliveries", "scheduledTaskId": "s"}),
        serde_json::json!({"type": "test_webhook_task", "scheduledTaskId": "s"}),
        serde_json::json!({"type": "replay_webhook_delivery", "scheduledTaskId": "s", "deliveryId": "d"}),
    ] {
        let mut frame = fields;
        frame["reqId"] = "r".into();
        frame["clientRequestId"] = "c".into();
        frame["machine"] = serde_json::json!({"nodeId": "node-b", "name": "Computer B"});
        let frame: ClientFrame = serde_json::from_value(frame).unwrap();
        assert_eq!(
            phone_frame_policy(&frame),
            PhoneFramePolicy::LocalUiOnly,
            "{frame:?}"
        );
        assert!(!phone_frame_allowed_for_grant(
            &frame,
            Owner,
            &[
                "orchestration:read",
                "orchestration:operate",
                "settings:write"
            ]
        ));
    }
}

/// The click that approves a control plan is the person's own, so a phone without owner trust cannot send it.
#[test]
fn a_click_on_a_control_plan_needs_owner_trust() {
    let resolve = |id: &str| ClientFrame::ResolveRequest {
        machine: None,
        req_id: "r".into(),
        client_request_id: "c".into(),
        thread_id: "thr_1".into(),
        request_id: id.into(),
        outcome: goat2_contracts::RequestOutcome::Accept,
        text: None,
        answers: None,
        option_id: None,
    };
    assert!(needs_owner_trust(&resolve("grant_control_1")));
    assert!(!needs_owner_trust(&resolve("grant_1")));
}
