//! Unit tests for `HostRpcClientHandle`, `goat2-contracts` ClientFrame/HostFrame wire round-trips
//! (including structured cursors and non-terminal `GitActionProgress`), epoch fencing, and redaction (`M1-B`).

use crate::rpc_ffi::{
    FfiRpcError, FfiRpcInboundEvent, FfiRpcRequestSpec, FfiRpcSessionConfig, FfiRpcWireProtocol,
    FfiStreamTopic, HostRpcClientHandle, WS_CLOSE_REVOKED, default_rpc_session_config,
};
use goat2_contracts::terminal::TerminalCursor;
use goat2_contracts::{
    AgentSurfaceErrorCode, CardCursor, ClientFrame, CommandError, CommandValue, Epoch,
    GitActionProgressEvent, GitStackedAction, HostFrame, ThreadCursor, ThreadId,
};

#[test]
fn host_rpc_handle_round_trips_real_goat2_contracts_client_and_host_frames() {
    let handle = HostRpcClientHandle::new();
    let cfg = default_rpc_session_config();
    assert_eq!(cfg.default_timeout_ms, 30_000);
    assert_eq!(cfg.wire_protocol, FfiRpcWireProtocol::HostWs);

    let att = handle
        .attach_socket("env-1".into(), "sock-1".into())
        .unwrap();
    assert_eq!(att.attachment_epoch, 1);

    // 1. Outbound command deserializes cleanly as real `ClientFrame::LocateThread`.
    let out = handle
        .begin_request(
            FfiRpcRequestSpec {
                environment_id: "env-1".into(),
                method: "locate_thread".into(),
                params_json: r#"{"threadId":"thr-123"}"#.into(),
                timeout_ms: Some(1_000),
            },
            "sock-1".into(),
            att.attachment_epoch,
            Some("idem-locate-1".into()),
            5_000,
        )
        .unwrap();
    let req_id = out.request_id.clone().unwrap();
    assert!(!format!("{out:?}").contains("thr-123"));

    let decoded_cmd: ClientFrame =
        serde_json::from_str(&out.payload_json).expect("outbound command is valid ClientFrame");
    assert!(matches!(
        decoded_cmd,
        ClientFrame::LocateThread {
            req_id: ref r,
            client_request_id: ref c,
            ..
        } if r == &req_id && c == "idem-locate-1"
    ));

    // 2. Real serialized `HostFrame::command_ok` settles the pending request cleanly.
    let host_ok = serde_json::to_string(&HostFrame::command_ok(
        req_id.clone(),
        CommandValue::default(),
    ))
    .unwrap();
    let ok_ev = handle
        .handle_ingress_frame(
            "env-1".into(),
            "sock-1".into(),
            att.attachment_epoch,
            host_ok,
        )
        .unwrap();
    assert!(matches!(
        ok_ev,
        FfiRpcInboundEvent::Response { ref envelope, .. }
            if envelope.request_id == req_id && envelope.error.is_none()
    ));

    // 3. Outbound subscribe_fleet_summary + unsubscribe round-trip cleanly.
    let sub = handle
        .subscribe(
            "scope-a".into(),
            "sock-1".into(),
            att.attachment_epoch,
            FfiStreamTopic {
                environment_id: "env-1".into(),
                topic: "subscribe_fleet_summary".into(),
                cursor: None,
            },
            None,
        )
        .unwrap();
    let sub_id = sub.subscription_id.clone().unwrap();
    let decoded_sub: ClientFrame = serde_json::from_str(&sub.payload_json).unwrap();
    assert!(matches!(
        decoded_sub,
        ClientFrame::SubscribeFleetSummary { sub_id: ref s } if s == &sub_id
    ));

    let unsubs = handle.remove_scope("scope-a".into()).unwrap();
    assert_eq!(unsubs.len(), 1);
    let decoded_unsub: ClientFrame = serde_json::from_str(&unsubs[0].payload_json).unwrap();
    assert!(matches!(
        decoded_unsub,
        ClientFrame::Unsubscribe { sub_id: ref s } if s == &sub_id
    ));
}

#[test]
fn host_ws_structured_cursors_and_resume_after_round_trip_all_four_contract_frames() {
    let handle = HostRpcClientHandle::new();
    let att = handle
        .attach_socket("env-1".into(), "sock-1".into())
        .unwrap();

    // 1. CardsCaughtUp (CardCursor) -> resume SubscribeCards with structured `after`.
    let sub_cards = handle
        .subscribe(
            "scope-cards".into(),
            "sock-1".into(),
            att.attachment_epoch,
            FfiStreamTopic {
                environment_id: "env-1".into(),
                topic: "subscribe_cards".into(),
                cursor: None,
            },
            None,
        )
        .unwrap();
    assert!(matches!(
        serde_json::from_str::<ClientFrame>(&sub_cards.payload_json).unwrap(),
        ClientFrame::SubscribeCards { after: None, .. }
    ));
    let cards_sub_id = sub_cards.subscription_id.unwrap();
    let card_cursor = CardCursor {
        epoch: Epoch::from("ep-cards-1"),
        card_seq: 42,
        remotes: Vec::new(),
    };
    let cards_ev = handle
        .handle_ingress_frame(
            "env-1".into(),
            "sock-1".into(),
            att.attachment_epoch,
            serde_json::to_string(&HostFrame::CardsCaughtUp {
                sub_id: cards_sub_id,
                cursor: card_cursor.clone(),
                remotes_truncated: Vec::new(),
                delta: false,
                event_log_id: None,
            })
            .unwrap(),
        )
        .unwrap();
    let saved_card_cursor = match cards_ev {
        FfiRpcInboundEvent::SubscriptionEvent { topic, .. } => topic.cursor.expect("card cursor"),
        other => panic!("expected SubscriptionEvent, got {other:?}"),
    };
    let resumed_cards = handle
        .subscribe(
            "scope-cards".into(),
            "sock-1".into(),
            att.attachment_epoch,
            FfiStreamTopic {
                environment_id: "env-1".into(),
                topic: "subscribe_cards".into(),
                cursor: Some(saved_card_cursor),
            },
            None,
        )
        .unwrap();
    assert!(matches!(
        serde_json::from_str::<ClientFrame>(&resumed_cards.payload_json).unwrap(),
        ClientFrame::SubscribeCards { after: Some(ref c), .. } if c == &card_cursor
    ));

    // 2. ThreadCaughtUp (ThreadCursor) -> resume SubscribeThread with structured `after`.
    let sub_thread = handle
        .subscribe(
            "scope-thread".into(),
            "sock-1".into(),
            att.attachment_epoch,
            FfiStreamTopic {
                environment_id: "env-1".into(),
                topic: "subscribe_thread".into(),
                cursor: None,
            },
            Some(r#"{"threadId":"thr-77"}"#.into()),
        )
        .unwrap();
    let thread_sub_id = sub_thread.subscription_id.unwrap();
    let thread_cursor = ThreadCursor {
        epoch: Epoch::from("ep-thr-1"),
        seq: 19,
    };
    let thread_ev = handle
        .handle_ingress_frame(
            "env-1".into(),
            "sock-1".into(),
            att.attachment_epoch,
            serde_json::to_string(&HostFrame::ThreadCaughtUp {
                machine: None,
                sub_id: thread_sub_id,
                thread_id: ThreadId::from("thr-77"),
                cursor: thread_cursor.clone(),
                inherited_history: None,
                native_agents: Vec::new(),
                native_agents_truncated: 0,
                native_agents_from: None,
                last_settled_turn_id: None,
                replay_rule: 0,
                card: None,
                fold: None,
                folded_turns: Vec::new(),
                replay_gap: None,
                event_log_id: None,
            })
            .unwrap(),
        )
        .unwrap();
    let saved_thread_cursor = match thread_ev {
        FfiRpcInboundEvent::SubscriptionEvent { topic, .. } => topic.cursor.expect("thread cursor"),
        other => panic!("expected SubscriptionEvent, got {other:?}"),
    };
    let resumed_thread = handle
        .subscribe(
            "scope-thread".into(),
            "sock-1".into(),
            att.attachment_epoch,
            FfiStreamTopic {
                environment_id: "env-1".into(),
                topic: "subscribe_thread".into(),
                cursor: Some(saved_thread_cursor),
            },
            Some(r#"{"threadId":"thr-77"}"#.into()),
        )
        .unwrap();
    assert!(matches!(
        serde_json::from_str::<ClientFrame>(&resumed_thread.payload_json).unwrap(),
        ClientFrame::SubscribeThread { after: Some(ref c), .. } if c == &thread_cursor
    ));

    // 3 & 4. TerminalOutput & TerminalResume (TerminalCursor) -> resume SubscribeTerminal with `after`.
    let sub_term = handle
        .subscribe(
            "scope-term".into(),
            "sock-1".into(),
            att.attachment_epoch,
            FfiStreamTopic {
                environment_id: "env-1".into(),
                topic: "subscribe_terminal".into(),
                cursor: None,
            },
            Some(r#"{"terminalId":"term-1","cols":80,"rows":24}"#.into()),
        )
        .unwrap();
    assert!(matches!(
        serde_json::from_str::<ClientFrame>(&sub_term.payload_json).unwrap(),
        ClientFrame::SubscribeTerminal { after: None, .. }
    ));
    let term_sub_id = sub_term.subscription_id.unwrap();
    let term_cursor_1 = TerminalCursor {
        epoch: 2,
        position: 100,
    };
    let term_cursor_2 = TerminalCursor {
        epoch: 2,
        position: 250,
    };

    let out_ev = handle
        .handle_ingress_frame(
            "env-1".into(),
            "sock-1".into(),
            att.attachment_epoch,
            serde_json::to_string(&HostFrame::TerminalOutput {
                sub_id: term_sub_id.clone(),
                terminal_id: "term-1".into(),
                cursor: term_cursor_1,
                data: "hello\n".into(),
                gap: None,
                reset: None,
                seq: None,
            })
            .unwrap(),
        )
        .unwrap();
    assert!(matches!(
        out_ev,
        FfiRpcInboundEvent::SubscriptionEvent { ref frame_type, .. } if frame_type == "terminal_output"
    ));

    let resume_ev = handle
        .handle_ingress_frame(
            "env-1".into(),
            "sock-1".into(),
            att.attachment_epoch,
            serde_json::to_string(&HostFrame::TerminalResume {
                sub_id: term_sub_id,
                terminal_id: "term-1".into(),
                cursor: term_cursor_2,
                resumed: true,
            })
            .unwrap(),
        )
        .unwrap();
    let saved_term_cursor = match resume_ev {
        FfiRpcInboundEvent::SubscriptionEvent { topic, .. } => topic.cursor.expect("term cursor"),
        other => panic!("expected SubscriptionEvent, got {other:?}"),
    };
    let resumed_term = handle
        .subscribe(
            "scope-term".into(),
            "sock-1".into(),
            att.attachment_epoch,
            FfiStreamTopic {
                environment_id: "env-1".into(),
                topic: "subscribe_terminal".into(),
                cursor: Some(saved_term_cursor),
            },
            Some(r#"{"terminalId":"term-1","cols":80,"rows":24}"#.into()),
        )
        .unwrap();
    assert!(matches!(
        serde_json::from_str::<ClientFrame>(&resumed_term.payload_json).unwrap(),
        ClientFrame::SubscribeTerminal { after: Some(ref c), .. } if c == &term_cursor_2
    ));
}

#[test]
fn git_action_progress_is_non_terminal_before_final_error_or_success() {
    let handle = HostRpcClientHandle::new();
    let att = handle
        .attach_socket("env-1".into(), "sock-1".into())
        .unwrap();

    // Case A: GitRunAction -> GitActionProgress (non-terminal) -> final command_err (permission denied).
    let git_req_1 = handle
        .begin_request(
            FfiRpcRequestSpec {
                environment_id: "env-1".into(),
                method: "git_run_action".into(),
                params_json: r#"{"cwd":"/repo","action":"commit"}"#.into(),
                timeout_ms: Some(5_000),
            },
            "sock-1".into(),
            att.attachment_epoch,
            Some("idem-git-1".into()),
            1_000,
        )
        .unwrap();
    assert!(matches!(
        serde_json::from_str::<ClientFrame>(&git_req_1.payload_json).unwrap(),
        ClientFrame::GitRunAction { .. }
    ));
    let req_id_1 = git_req_1.request_id.unwrap();

    let progress_frame = serde_json::to_string(&HostFrame::GitActionProgress {
        machine: None,
        req_id: req_id_1.clone(),
        cwd: "/repo".into(),
        action: GitStackedAction::Commit,
        event: GitActionProgressEvent::HookStarted {
            hook_name: "pre-commit".into(),
        },
    })
    .unwrap();
    let prog_ev = handle
        .handle_ingress_frame(
            "env-1".into(),
            "sock-1".into(),
            att.attachment_epoch,
            progress_frame,
        )
        .unwrap();
    assert!(matches!(
        prog_ev,
        FfiRpcInboundEvent::RequestProgress {
            ref request_id,
            ref frame_type,
            ..
        } if request_id == &req_id_1 && frame_type == "git_action_progress"
    ));
    assert_eq!(handle.snapshot().unwrap().pending_request_count, 1);

    // Final permission_denied command_result settles req_id_1!
    let denied = serde_json::to_string(&HostFrame::command_err(
        req_id_1.clone(),
        CommandError {
            code: AgentSurfaceErrorCode::PermissionDenied,
            reason: "scope_denied".into(),
            message: "SECRET_GIT_DENY".into(),
            retryable: false,
            details: None,
        },
    ))
    .unwrap();
    let err_ev = handle
        .handle_ingress_frame(
            "env-1".into(),
            "sock-1".into(),
            att.attachment_epoch,
            denied,
        )
        .unwrap();
    assert!(!format!("{err_ev:?}").contains("SECRET_GIT_DENY"));
    assert!(matches!(
        err_ev,
        FfiRpcInboundEvent::Response { ref envelope, .. }
            if envelope.request_id == req_id_1
                && envelope.error.as_ref().is_some_and(|e| e.code == -32001)
    ));
    assert_eq!(handle.snapshot().unwrap().pending_request_count, 0);

    // Case B: GitRunAction -> GitActionProgress -> final command_ok settles req_id_2!
    let git_req_2 = handle
        .begin_request(
            FfiRpcRequestSpec {
                environment_id: "env-1".into(),
                method: "git_run_action".into(),
                params_json: r#"{"cwd":"/repo","action":"commit"}"#.into(),
                timeout_ms: Some(5_000),
            },
            "sock-1".into(),
            att.attachment_epoch,
            Some("idem-git-2".into()),
            1_010,
        )
        .unwrap();
    let req_id_2 = git_req_2.request_id.unwrap();
    let prog_2 = serde_json::to_string(&HostFrame::GitActionProgress {
        machine: None,
        req_id: req_id_2.clone(),
        cwd: "/repo".into(),
        action: GitStackedAction::Commit,
        event: GitActionProgressEvent::HookStarted {
            hook_name: "commit-msg".into(),
        },
    })
    .unwrap();
    assert!(matches!(
        handle
            .handle_ingress_frame(
                "env-1".into(),
                "sock-1".into(),
                att.attachment_epoch,
                prog_2
            )
            .unwrap(),
        FfiRpcInboundEvent::RequestProgress { .. }
    ));
    assert_eq!(handle.snapshot().unwrap().pending_request_count, 1);

    let ok_2 = serde_json::to_string(&HostFrame::command_ok(
        req_id_2.clone(),
        CommandValue::default(),
    ))
    .unwrap();
    assert!(matches!(
        handle
            .handle_ingress_frame("env-1".into(), "sock-1".into(), att.attachment_epoch, ok_2)
            .unwrap(),
        FfiRpcInboundEvent::Response { ref envelope, .. }
            if envelope.request_id == req_id_2 && envelope.error.is_none()
    ));
    assert_eq!(handle.snapshot().unwrap().pending_request_count, 0);
}

#[test]
fn host_rpc_handle_rejects_bad_config_redacts_malformed_json_and_fences_a_b_a() {
    let mut cfg = default_rpc_session_config();
    cfg.max_frame_bytes = 0;
    assert!(matches!(
        HostRpcClientHandle::with_config(cfg),
        Err(FfiRpcError::InvalidRequest { .. })
    ));

    let small = FfiRpcSessionConfig {
        wire_protocol: FfiRpcWireProtocol::HostWs,
        max_frame_bytes: 128,
        max_pending_requests: 4,
        max_pending_per_env: 2,
        max_active_subscriptions: 4,
        default_timeout_ms: 1_000,
        max_timeout_ms: 5_000,
    };
    let handle = HostRpcClientHandle::with_config(small).unwrap();
    let a1 = handle
        .attach_socket("env-1".into(), "sock-a".into())
        .unwrap();
    let _b = handle
        .attach_socket("env-1".into(), "sock-b".into())
        .unwrap();
    let a2 = handle
        .attach_socket("env-1".into(), "sock-a".into())
        .unwrap();

    let stale_close = handle
        .on_socket_closed(
            "env-1".into(),
            "sock-a".into(),
            a1.attachment_epoch,
            Some(WS_CLOSE_REVOKED),
        )
        .unwrap();
    assert!(!stale_close.was_active);
    assert!(!stale_close.revoked);

    let sentinel = "SECRET_FRAME_PAYLOAD_7741";
    let err = handle
        .handle_ingress_frame(
            "env-1".into(),
            "sock-a".into(),
            a2.attachment_epoch,
            format!("not-json-{sentinel}"),
        )
        .unwrap_err();
    assert!(matches!(err, FfiRpcError::MalformedFrame { .. }));
    assert!(!err.to_string().contains(sentinel));
}

#[test]
fn structured_host_command_error_and_subscription_replay_survive_rpc_ffi() {
    let handle = HostRpcClientHandle::new();
    let cfg = default_rpc_session_config();
    assert_eq!(cfg.max_pending_requests, 1024);
    assert_eq!(cfg.max_pending_per_env, 128);

    let att1 = handle
        .attach_socket("env-1".into(), "sock-1".into())
        .unwrap();

    // 1. Structured CommandError message, code, and reason survive through FfiRpcErrorPayload.
    let out = handle
        .begin_request(
            FfiRpcRequestSpec {
                environment_id: "env-1".into(),
                method: "git_run_action".into(),
                params_json: r#"{"cwd":"/repo","action":"push"}"#.into(),
                timeout_ms: Some(5_000),
            },
            "sock-1".into(),
            att1.attachment_epoch,
            Some("idem-err-1".into()),
            1_000,
        )
        .unwrap();
    let req_id = out.request_id.unwrap();

    let rejected = serde_json::to_string(&HostFrame::command_err(
        req_id.clone(),
        CommandError {
            code: AgentSurfaceErrorCode::PermissionDenied,
            reason: "remote_push_disabled".into(),
            message: "Remote push is disabled on this host.".into(),
            retryable: false,
            details: None,
        },
    ))
    .unwrap();
    let ev = handle
        .handle_ingress_frame(
            "env-1".into(),
            "sock-1".into(),
            att1.attachment_epoch,
            rejected,
        )
        .unwrap();
    match &ev {
        FfiRpcInboundEvent::Response { envelope, .. } => {
            let err = envelope.error.as_ref().expect("structured host error");
            assert_eq!(err.code, -32001);
            assert_eq!(err.error_code.as_deref(), Some("permission_denied"));
            assert_eq!(err.error_reason.as_deref(), Some("remote_push_disabled"));
            assert_eq!(err.detail_message, "Remote push is disabled on this host.");
            assert!(err.data_json.is_some());
        }
        other => panic!("expected Response, got {other:?}"),
    }
    let dbg = format!("{ev:?}");
    assert!(!dbg.contains("Remote push is disabled"));
    assert!(!dbg.contains("remote_push_disabled"));
    assert!(!dbg.contains("permission_denied"));

    // 2. Subscription replay survives socket disconnect/reconnect across FFI with latest cursor.
    let sub = handle
        .subscribe(
            "scope-thread".into(),
            "sock-1".into(),
            att1.attachment_epoch,
            FfiStreamTopic {
                environment_id: "env-1".into(),
                topic: "subscribe_thread".into(),
                cursor: None,
            },
            Some(r#"{"threadId":"thr-9"}"#.into()),
        )
        .unwrap();
    let sub_id = sub.subscription_id.unwrap();
    let thread_cursor = ThreadCursor {
        epoch: Epoch::from("ep-9"),
        seq: 77,
    };
    handle
        .handle_ingress_frame(
            "env-1".into(),
            "sock-1".into(),
            att1.attachment_epoch,
            serde_json::to_string(&HostFrame::ThreadCaughtUp {
                machine: None,
                sub_id,
                thread_id: ThreadId::from("thr-9"),
                cursor: thread_cursor.clone(),
                inherited_history: None,
                native_agents: Vec::new(),
                native_agents_truncated: 0,
                native_agents_from: None,
                last_settled_turn_id: None,
                replay_rule: 0,
                card: None,
                fold: None,
                folded_turns: Vec::new(),
                replay_gap: None,
                event_log_id: None,
            })
            .unwrap(),
        )
        .unwrap();

    handle
        .on_socket_closed("env-1".into(), "sock-1".into(), att1.attachment_epoch, None)
        .unwrap();
    let att2 = handle
        .attach_socket("env-1".into(), "sock-2".into())
        .unwrap();
    let replayed = handle
        .replay_subscriptions_for_environment(
            "env-1".into(),
            "sock-2".into(),
            att2.attachment_epoch,
        )
        .unwrap();
    assert_eq!(replayed.len(), 1);
    assert!(matches!(
        serde_json::from_str::<ClientFrame>(&replayed[0].payload_json).unwrap(),
        ClientFrame::SubscribeThread { after: Some(ref c), .. } if c == &thread_cursor
    ));
}
