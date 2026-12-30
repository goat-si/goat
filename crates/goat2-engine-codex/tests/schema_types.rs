//! Hand-written protocol types and Codex 0.179.0/0.180.0 wire additions validated against the
//! pinned codex 0.180.0 schema, plus negative controls ensuring bad frames fail validation.

mod support;

use std::path::PathBuf;

use goat2_contracts::{ThreadId, TurnItemBody, TurnItemStatus};
use goat2_engine_codex::items::{ItemContext, completed_item, started_item};
use goat2_engine_codex::protocol::client::{
    InitializeParams, ThreadMetadataListParams, ThreadMetadataListResponse, ThreadOptions,
    ThreadSettingsUpdateParams, ThreadTurnsListParams, TurnInterruptParams,
    TurnSettingsUpdateParams, TurnStartParams, TurnStatusWire, TurnsListResponse, UserInput,
    turn_start_params, turn_steer_params,
};
use goat2_engine_codex::protocol::server::{
    CommandApprovalResponse, CommandDecision, ElicitationAction, ElicitationResponse,
    FileChangeApprovalResponse, FileChangeDecision, NetworkPolicyAmendment, Notification,
    ParsedRequest, PermissionsApprovalResponse, ServerRequest, ThreadItem, UserInputResponse,
    parse_notification, parse_server_request,
};
use goat2_engine_codex::protocol::{RpcId, methods, notification_frame, request_frame};
use goat2_engine_codex::realtime::{
    RealtimeConversationVersion, RealtimeNotification, RealtimeOutputModality,
    ThreadRealtimeListVoicesParams, ThreadRealtimeStartParams, ThreadRealtimeStartTransport,
};
use goat2_usage::codex::usage;
use serde_json::{Value, json};
use support::schema::SchemaBook;

fn as_request(method: &str, params: impl serde::Serialize) -> Value {
    request_frame(
        &RpcId::Int(1),
        method,
        serde_json::to_value(params).unwrap(),
    )
}

fn options(mcp: bool) -> ThreadOptions {
    ThreadOptions {
        model: Some("gpt-6-luna".into()),
        cwd: "/tmp/goat2".into(),
        approval_policy: Some("on-request".into()),
        sandbox: Some("workspace-write".into()),
        developer_instructions: Some("Be brief.".into()),
        goat_mcp: mcp.then(|| {
            (
                "http://127.0.0.1:3873/mcp".into(),
                "token0123456789abcdef".into(),
            )
        }),
        ..Default::default()
    }
}

fn realtime_start(voice: Option<&str>, session_id: &str) -> ThreadRealtimeStartParams {
    ThreadRealtimeStartParams {
        thread_id: "t".into(),
        output_modality: RealtimeOutputModality::Audio,
        version: Some(RealtimeConversationVersion::V3),
        transport: Some(ThreadRealtimeStartTransport::Webrtc {
            sdp: "v=0\r\n".into(),
        }),
        voice: voice.map(str::to_owned),
        model: None,
        prompt: None,
        realtime_session_id: None,
        voice_session_id: Some(session_id.into()),
        initial_items: None,
        backend_reasoning_status: None,
        include_startup_context: Some(true),
    }
}

fn item_ctx(thread_id: &ThreadId) -> ItemContext<'_> {
    ItemContext {
        thread_id,
        codex_thread_id: "codex-thr",
        turn_id: "turn_1",
        ordinal: 1,
        started_at_ms: Some(1_700_000_000_000),
        completed_at_ms: 1_700_000_001_000,
        root: Some("/workspace"),
    }
}

fn completed_notif(item: Value) -> Value {
    json!({"method": "item/completed", "params": {"threadId": "codex-thr", "turnId": "turn_1", "completedAtMs": 1_700_000_001_000i64, "item": item}})
}

#[test]
fn pinned_schema_and_outbound_requests_are_valid() {
    assert_eq!(goat2_engine_codex::CODEX_SCHEMA_VERSION, "0.180.0");
    assert!(support::schema::bundle_path().is_file());
    let mut book = SchemaBook::load();
    let tid = "01a22232-ada4-7c81-9bb6-b71d391de842";
    let frames = vec![
        as_request(methods::INITIALIZE, InitializeParams::goat("0.0.0")),
        as_request(methods::THREAD_START, options(true).start_params()),
        as_request(methods::THREAD_START, options(false).start_params()),
        as_request(methods::THREAD_RESUME, options(true).resume_params(tid)),
        as_request(methods::THREAD_FORK, options(true).fork_params(tid)),
        as_request(
            methods::THREAD_TURNS_LIST,
            ThreadTurnsListParams::recent("t"),
        ),
        as_request(
            methods::THREAD_METADATA_LIST,
            ThreadMetadataListParams::new("t", Some("u"), Some("cur_1"), Some(64)),
        ),
        as_request(
            methods::TURN_SETTINGS_UPDATE,
            TurnSettingsUpdateParams {
                thread_id: "t".into(),
                turn_id: "u".into(),
                model: Some("gpt-6-luna".into()),
                effort: Some("high".into()),
                service_tier: Some(None),
                approvals_reviewer: "auto_review".into(),
            },
        ),
        as_request(
            methods::THREAD_SETTINGS_UPDATE,
            ThreadSettingsUpdateParams {
                thread_id: "t".into(),
                model: "gpt-6-luna".into(),
                effort: None,
                service_tier: None,
                approval_policy: json!("on-request"),
                approvals_reviewer: "user".into(),
                sandbox_policy: json!({"type": "workspaceWrite"}),
            },
        ),
        as_request(
            "thread/items/read",
            json!({"threadId": "t", "turnId": "u", "itemIds": ["item_1"]}),
        ),
        as_request(
            methods::TURN_START,
            TurnStartParams {
                client_turn_id: Some("run-1".into()),
                additional_context: goat2_engine_codex::context::additional_context(
                    "## GOAT rules\n\nBe careful.",
                ),
                ..turn_start_params("t", vec![UserInput::text("hi")], None, None, None)
            },
        ),
        as_request(
            methods::TURN_START,
            turn_start_params(
                "t",
                vec![
                    UserInput::text("hello"),
                    UserInput::LocalImage {
                        path: PathBuf::from("/tmp/a.png"),
                    },
                    UserInput::Image {
                        url: "data:image/png;base64,iVBORw0KGgo=".into(),
                    },
                    UserInput::Skill {
                        name: "review".into(),
                        path: PathBuf::from("/home/me/.codex/skills/review/SKILL.md"),
                    },
                ],
                Some("goat-msg-1"),
                Some("gpt-6-luna"),
                Some("low"),
            ),
        ),
        as_request(
            methods::TURN_STEER,
            turn_steer_params("t", "u", vec![UserInput::text("more")], Some("goat-msg-2")),
        ),
        as_request(
            methods::TURN_INTERRUPT,
            TurnInterruptParams {
                thread_id: "t".into(),
                turn_id: "u".into(),
            },
        ),
        as_request("config/read", json!({"cwd": null, "includeLayers": false})),
        as_request("hooks/list", json!({"cwds": ["/tmp/goat2"]})),
        as_request(
            methods::THREAD_REALTIME_LIST_VOICES,
            ThreadRealtimeListVoicesParams {},
        ),
        as_request(methods::THREAD_REALTIME_START, realtime_start(None, "vs_1")),
        as_request(
            methods::THREAD_REALTIME_START,
            realtime_start(Some("marin"), "vs_2"),
        ),
    ];
    for frame in frames {
        book.validate("ClientRequest", &frame)
            .unwrap_or_else(|e| panic!("{} rejected: {e}\n{frame}", frame["method"]));
    }
    book.validate(
        "ClientNotification",
        &notification_frame(methods::INITIALIZED, Value::Null),
    )
    .unwrap();
}

#[test]
fn every_response_body_is_schema_valid() {
    let mut book = SchemaBook::load();
    for decision in [
        CommandDecision::Accept,
        CommandDecision::AcceptForSession,
        CommandDecision::AcceptWithExecpolicyAmendment {
            execpolicy_amendment: vec!["touch".into()],
        },
        CommandDecision::ApplyNetworkPolicyAmendment {
            network_policy_amendment: NetworkPolicyAmendment {
                host: "example.com".into(),
                action: "allow".into(),
            },
        },
        CommandDecision::Decline,
        CommandDecision::Cancel,
    ] {
        let body = serde_json::to_value(CommandApprovalResponse { decision }).unwrap();
        book.validate("CommandExecutionRequestApprovalResponse", &body)
            .unwrap_or_else(|e| panic!("{body}: {e}"));
    }
    for decision in [
        FileChangeDecision::Accept,
        FileChangeDecision::AcceptForSession,
        FileChangeDecision::Decline,
        FileChangeDecision::Cancel,
    ] {
        let body = serde_json::to_value(FileChangeApprovalResponse { decision }).unwrap();
        book.validate("FileChangeRequestApprovalResponse", &body)
            .unwrap_or_else(|e| panic!("{body}: {e}"));
    }
    let requested = json!({"fileSystem": {"write": ["/tmp/x"]}, "network": null});
    for body in [
        PermissionsApprovalResponse::grant(&requested, false),
        PermissionsApprovalResponse::grant(&requested, true),
        PermissionsApprovalResponse::decline(),
    ] {
        book.validate(
            "PermissionsRequestApprovalResponse",
            &serde_json::to_value(body).unwrap(),
        )
        .unwrap();
    }
    let answers = serde_json::to_value(UserInputResponse::new([(
        "q1".to_string(),
        vec!["Yes".to_string()],
    )]))
    .unwrap();
    book.validate("ToolRequestUserInputResponse", &answers)
        .unwrap();
    for (action, content) in [
        (ElicitationAction::Accept, Some(json!({"approval": "once"}))),
        (ElicitationAction::Decline, None),
        (ElicitationAction::Cancel, None),
    ] {
        book.validate(
            "McpServerElicitationRequestResponse",
            &serde_json::to_value(ElicitationResponse { action, content }).unwrap(),
        )
        .unwrap();
    }
}

#[test]
fn negative_controls_fail() {
    let mut book = SchemaBook::load();
    assert!(
        book.validate(
            "ClientRequest",
            &json!({"id": 1, "method": "turn/steer", "params": {"threadId": "t", "input": []}})
        )
        .is_err()
    );
    assert!(
        book.validate(
            "CommandExecutionRequestApprovalResponse",
            &json!({"decision": "approve"})
        )
        .is_err()
    );
    assert!(
        book.validate(
            "ClientRequest",
            &json!({"id": 1, "method": "thread/explode", "params": {}})
        )
        .is_err()
    );
    assert!(book.validate("v2/NoSuchType", &json!({})).is_err());
}

#[test]
fn consumed_inbound_shapes_and_0_179_0_180_additions_validate_and_decode() {
    let mut book = SchemaBook::load();
    let tid = ThreadId::new("thr");
    let ctx = item_ctx(&tid);

    let known_notifs = [
        json!({"method": "turn/started", "params": {"threadId": "t", "turn": {"id": "u", "items": [], "status": "inProgress", "error": null, "startedAt": null, "completedAt": null, "durationMs": null, "itemsView": "notLoaded"}}}),
        json!({"method": "item/agentMessage/delta", "params": {"threadId": "t", "turnId": "u", "itemId": "msg_1", "delta": "hi"}}),
        json!({"method": "turn/plan/updated", "params": {"threadId": "t", "turnId": "u", "explanation": null, "plan": [{"step": "one", "status": "pending"}]}}),
        json!({"method": "serverRequest/resolved", "params": {"threadId": "t", "requestId": 0}}),
        json!({"method": "item/autoApprovalReview/started", "params": {"threadId": "t", "turnId": "u", "reviewId": "r", "targetItemId": "i", "startedAtMs": 1, "review": {"status": "inProgress"}, "action": {"type": "command", "command": "ls", "cwd": "/w", "source": "shell"}}}),
        json!({"method": "item/autoApprovalReview/completed", "params": {"threadId": "t", "turnId": "u", "reviewId": "r", "targetItemId": null, "startedAtMs": 1, "completedAtMs": 2, "decisionSource": "agent", "review": {"status": "denied", "riskLevel": "high", "rationale": "no"}, "action": {"type": "networkAccess", "host": "example.test", "port": 443, "protocol": "https", "target": "example.test:443"}}}),
        json!({"method": "autoApprovalReview/strictReviewRequired", "params": {"threadId": "t", "turnId": "u", "startedAtMs": 1}}),
        json!({"method": "guardianWarning", "params": {"threadId": "t", "message": "careful"}}),
        json!({"method": "model/rerouted", "params": {"threadId": "t", "turnId": "u", "fromModel": "a", "toModel": "b", "reason": "highRiskCyberActivity"}}),
        json!({"method": "model/safetyBuffering/updated", "params": {"threadId": "t", "turnId": "u", "model": "a", "reasons": [], "useCases": [], "showBufferingUi": true}}),
        json!({"method": "mcpServer/startupStatus/updated", "params": {"threadId": null, "name": "docs", "status": "failed", "error": "exit 1"}}),
        json!({"method": "error", "params": {"threadId": "thr_1", "turnId": "turn_1", "willRetry": true, "error": {"message": "Gateway spend limit exceeded", "codexErrorInfo": "gatewaySpendLimitExceeded", "additionalDetails": null}}}),
    ];
    for sample in known_notifs {
        book.validate("ServerNotification", &sample)
            .unwrap_or_else(|e| panic!("{sample}: {e}"));
        let parsed =
            parse_notification(sample["method"].as_str().unwrap(), sample["params"].clone());
        assert!(
            !matches!(
                parsed,
                Notification::Unknown { .. } | Notification::Malformed { .. }
            ),
            "{sample} -> {parsed:?}"
        );
    }

    // 0.179.0 unknown notifications & realtime non-frame items validate and skip cleanly.
    for sample in [
        json!({"method": "thread/sample/textDelta", "params": {"requestId": 7, "delta": "provisional"}}),
        json!({"method": "thread/search/partial", "params": {"requestId": "req-1", "data": []}}),
        json!({"method": "thread/realtime/item/completed", "params": {"threadId": "thr_rt", "item": {"id": "rt_2", "realtimeSessionId": "s1", "observedAtMs": 1_700_000_003_000i64, "type": "turnInputAccepted", "handoff_id": "ho_1", "input": "run tests", "input_item_id": "in_1", "mode": "start", "source_event_ids": ["ev_1"], "turn_id": "turn_2"}}}),
        json!({"method": "thread/realtime/item/completed", "params": {"threadId": "thr_rt", "item": {"id": "rt_3", "realtimeSessionId": "s1", "type": "sessionInputSaved", "input": "tail", "input_item_id": "in_2", "reason": "sessionEnd", "source_event_ids": ["ev_2"]}}}),
    ] {
        book.validate("ServerNotification", &sample)
            .unwrap_or_else(|e| panic!("{sample}: {e}"));
        let method = sample["method"].as_str().unwrap();
        assert_eq!(
            parse_notification(method, sample["params"].clone()),
            Notification::Unknown {
                method: method.into()
            }
        );
    }

    // 0.179.0 realtime voice_transcript frame with observedAtMs.
    let rt_frame = json!({"method": "thread/realtime/item/completed", "params": {"threadId": "thr_rt", "item": {"id": "rt_1", "realtimeSessionId": "s1", "observedAtMs": 1_700_000_002_000i64, "type": "frame", "channels": {"voice_transcript": {"role": "assistant", "text": "Spoken reply"}}}}});
    book.validate("ServerNotification", &rt_frame).unwrap();
    assert_eq!(
        parse_notification("thread/realtime/item/completed", rt_frame["params"].clone()),
        Notification::Realtime(RealtimeNotification::ItemTranscript {
            thread_id: "thr_rt".into(),
            item_id: "rt_1".into(),
            role: "assistant".into(),
            text: "Spoken reply".into(),
            done: true,
        })
    );

    // 0.179.0 SpendControlLimitSnapshot unlimited + unit fields validate and map cleanly.
    for (limit, rem, plan, expected_id) in [
        ("unlimited", 100, "finserv", "primary"),
        ("200.00", 75, "law", "individual"),
    ] {
        let mut rl = json!({"limitId": "codex", "planType": plan, "individualLimit": {"limit": limit, "used": "50.00", "remainingPercent": rem, "resetsAt": 1_900_090_000, "unit": "usd"}});
        if limit == "unlimited" {
            rl["primary"] =
                json!({"usedPercent": 15, "windowDurationMins": 300, "resetsAt": 1_900_003_600});
        }
        let notif = json!({"method": "account/rateLimits/updated", "params": {"rateLimits": rl}});
        book.validate("ServerNotification", &notif).unwrap();
        let Notification::RateLimitsUpdated(snap) =
            parse_notification("account/rateLimits/updated", notif["params"].clone())
        else {
            panic!()
        };
        let w = usage::windows(&snap);
        assert_eq!(w.len(), 1);
        assert_eq!(w[0].id, expected_id);
    }

    // 0.179.0 item/completed additions (moderation, contentTokenCount, environmentId, imageMetadata)
    // and 0.180.0 agentMessage.fileEnvironment + classified functionCallOutput.
    let agent = json!({"method": "item/completed", "params": {"threadId": "codex-thr", "turnId": "turn_1", "completedAtMs": 1_700_000_001_000i64, "contentTokenCount": 42, "item": {"type": "agentMessage", "id": "msg_1", "text": "Hello", "phase": "final_answer", "moderation": {"moderated": false, "display": null, "promptWellbeingResults": null}}}});
    let mcp = completed_notif(
        json!({"type": "mcpToolCall", "id": "mcp_1", "server": "goat", "tool": "goat_call", "status": "completed", "arguments": {"path": "thread.list", "args": {}}, "environmentId": "env_1", "result": {"content": [{"type": "text", "text": "ok"}]}}),
    );
    let img = completed_notif(
        json!({"type": "imageGeneration", "id": "img_1", "status": "completed", "result": "", "savedPath": "/tmp/out.png", "imageMetadata": {"width": 1024, "height": 1024}}),
    );
    for frame in [&agent, &mcp, &img] {
        book.validate("ServerNotification", frame).unwrap();
        let Notification::ItemCompleted(n) =
            parse_notification("item/completed", frame["params"].clone())
        else {
            panic!()
        };
        assert_eq!(
            completed_item(&n.item, &ctx).unwrap().status,
            TurnItemStatus::Completed
        );
    }
    for env in [
        json!({"environmentId": "env_1", "workspaceRoots": ["/workspace"], "cwd": "/workspace/app"}),
        json!({"environmentId": "env_1", "workspaceRoots": []}),
        Value::Null,
    ] {
        let frame = completed_notif(
            json!({"type": "agentMessage", "id": "msg_1", "text": "See src/lib.rs", "phase": "final_answer", "fileEnvironment": env}),
        );
        book.validate("ServerNotification", &frame).unwrap();
        let Notification::ItemCompleted(n) =
            parse_notification("item/completed", frame["params"].clone())
        else {
            panic!()
        };
        assert!(
            matches!(completed_item(&n.item, &ctx).unwrap().body, TurnItemBody::AssistantMessage { ref text, .. } if text == "See src/lib.rs")
        );
    }
    for kind in ["toolResult", "delegation", "automation"] {
        let frame = completed_notif(
            json!({"type": "functionCallOutput", "id": "out_1", "name": "automation", "namespace": null, "output": "Check", "kind": kind, "isSteer": true}),
        );
        book.validate("ServerNotification", &frame).unwrap();
        let Notification::ItemCompleted(n) =
            parse_notification("item/completed", frame["params"].clone())
        else {
            panic!()
        };
        assert_eq!(n.item.id(), Some("out_1"));
        assert_eq!(started_item(&n.item, &ctx), None);
        assert_eq!(completed_item(&n.item, &ctx), None);
    }
    let later = completed_notif(
        json!({"type": "functionCallOutput", "id": "out_2", "name": "later", "output": [{"type": "inputText", "text": "x"}], "kind": "somethingLater", "laterField": {"a": 1}}),
    );
    let Notification::ItemCompleted(n) =
        parse_notification("item/completed", later["params"].clone())
    else {
        panic!()
    };
    assert_eq!(n.item.id(), Some("out_2"));

    // 0.179.0 ThreadTurnsListResponse, ThreadMetadataListResponse, ThreadItemsReadResponse.
    let file_edit_rec = json!({"turnId": "turn_1", "firstSeenOrdinal": 1, "sourceItemId": "msg_1", "record": {"type": "fileEdits", "cwd": "/workspace", "files": [{"path": "src/lib.rs", "added": 4, "removed": 1, "renamedTo": null}]}});
    let turns_resp = json!({"data": [{"id": "turn_1", "clientTurnId": "run_0179", "rootTurnId": "turn_1", "status": "completed", "items": [], "itemsView": "summary", "error": null, "startedAt": 1_700_000_000, "completedAt": 1_700_000_005, "durationMs": 5000, "metadata": {"data": [file_edit_rec], "nextCursor": "cur_2"}}], "nextCursor": null, "backwardsCursor": null, "itemsRevision": "rev_1"});
    book.validate("v2/ThreadTurnsListResponse", &turns_resp)
        .unwrap();
    let decoded_turns: TurnsListResponse = serde_json::from_value(turns_resp).unwrap();
    assert_eq!(
        decoded_turns.data[0].client_turn_id.as_deref(),
        Some("run_0179")
    );
    assert_eq!(
        decoded_turns.data[0].status,
        Some(TurnStatusWire::Completed)
    );
    assert_eq!(
        decoded_turns.data[0]
            .metadata
            .as_ref()
            .and_then(|m| m.next_cursor.as_deref()),
        Some("cur_2")
    );

    let meta_resp = json!({"data": [file_edit_rec], "nextCursor": null, "unavailableTurnIds": []});
    book.validate("v2/ThreadMetadataListResponse", &meta_resp)
        .unwrap();
    let decoded_meta: ThreadMetadataListResponse = serde_json::from_value(meta_resp).unwrap();
    assert_eq!(decoded_meta.data.len(), 1);

    let items_resp = json!({"data": [{"turnId": "turn_1", "startedAtMs": 1_700_000_000_000i64, "completedAtMs": 1_700_000_001_000i64, "outputDeferred": false, "item": {"type": "imageGeneration", "id": "img_def", "status": "completed", "imageRef": {"turnId": "turn_1", "itemId": "img_def", "index": 0, "width": 512, "height": 512, "sourceKey": null}, "imageMetadata": {"format": "png"}}}]});
    book.validate("v2/ThreadItemsReadResponse", &items_resp)
        .unwrap();
    let native: ThreadItem = serde_json::from_value(items_resp["data"][0]["item"].clone()).unwrap();
    assert_eq!(native.id(), Some("img_def"));

    // ServerRequest samples (including 0.179.0 elicitation.environmentId).
    for req in [
        json!({"id": 0, "method": "item/fileChange/requestApproval", "params": {"threadId": "t", "turnId": "u", "itemId": "i", "startedAtMs": 1, "reason": null}}),
        json!({"id": 42, "method": "mcpServer/elicitation/request", "params": {"threadId": "thr_1", "turnId": "turn_1", "serverName": "goat", "environmentId": "env_1", "mode": "form", "message": "Confirm", "requestedSchema": {"type": "object", "properties": {"approval": {"type": "string", "enum": ["once", "always"]}}, "required": ["approval"]}}}),
    ] {
        book.validate("ServerRequest", &req).unwrap();
        let parsed = parse_server_request(req["method"].as_str().unwrap(), req["params"].clone());
        assert!(
            matches!(parsed, ParsedRequest::Known(ref r) if req["method"] != "mcpServer/elicitation/request" || matches!(r.as_ref(), ServerRequest::Elicitation(p) if p.server_name == "goat"))
        );
    }
}
