use super::*;
use serde_json::json;

#[test]
fn p0_08_is_assistant_markdown_stream_strictly_gates_non_assistant_streams() {
    assert!(is_assistant_markdown_stream(None));
    assert!(is_assistant_markdown_stream(Some("")));
    assert!(is_assistant_markdown_stream(Some("assistant_text")));

    for rejected in [
        "command_output",
        "reasoning_text",
        "reasoning_summary_text",
        "plan_text",
        "file_change_output",
        "widget_html",
        "unknown",
        "ASSISTANT_TEXT",
    ] {
        assert!(
            !is_assistant_markdown_stream(Some(rejected)),
            "must reject stream kind {rejected}"
        );
    }
}

#[test]
fn p0_06_user_notified_never_misclassified_as_human_and_handles_placeholders_and_stall() {
    // ack/result -> Assistant with mirror dedup key, NEVER clears streaming or becomes Human
    let ack = json!({
        "seq": 10,
        "type": "user.notified",
        "runId": "run-1",
        "kind": "ack",
        "text": "Working on it!"
    })
    .to_string();
    let p_ack = classify_log_line(&ack, None).unwrap();
    assert!(!p_ack.clears_assistant_streaming);
    match p_ack.event {
        ProjectedLogEvent::UserNotified {
            role,
            suppressed_placeholder,
            mirror_dedup_key,
            stall,
            ..
        } => {
            assert_eq!(role, ProjectedMessageRole::Assistant);
            assert!(!suppressed_placeholder);
            assert_eq!(
                mirror_dedup_key.as_deref(),
                Some("reply:run-1:Working on it!")
            );
            assert!(stall.is_none());
        }
        other => panic!("unexpected event: {other:?}"),
    }

    // NO_REPLY and [SILENT] filtered as placeholders (P0-06, P1-08)
    for silent in ["NO_REPLY", "  no_reply ", "[SILENT]", "[silent]"] {
        let res = json!({
            "seq": 11,
            "type": "user.notified",
            "runId": "run-1",
            "kind": "result",
            "text": silent
        })
        .to_string();
        let p = classify_log_line(&res, None).unwrap();
        match p.event {
            ProjectedLogEvent::UserNotified {
                role,
                suppressed_placeholder,
                mirror_dedup_key,
                ..
            } => {
                assert_eq!(role, ProjectedMessageRole::Assistant);
                assert!(suppressed_placeholder);
                assert!(mirror_dedup_key.is_none());
            }
            other => panic!("unexpected event: {other:?}"),
        }
    }

    // Watchdog stall notice -> System with stop/wait actions (NEVER Human!)
    let stall_line = json!({
        "seq": 12,
        "type": "user.notified",
        "runId": null,
        "kind": "notice",
        "source": "watchdog",
        "text": "Worker has been quiet for 20 minutes.",
        "stall": {
            "threadId": "thr_w1",
            "runId": "run_w1",
            "lastActivityAt": "2026-12-20T10:00:00Z"
        }
    })
    .to_string();
    let p_stall = classify_log_line(&stall_line, None).unwrap();
    assert!(!p_stall.clears_assistant_streaming);
    match p_stall.event {
        ProjectedLogEvent::UserNotified { role, stall, .. } => {
            assert_eq!(role, ProjectedMessageRole::System);
            let s = stall.expect("stall metadata required");
            assert_eq!(s.dedup_key, "stall:thr_w1:run_w1:2026-12-20T10:00:00Z");
            assert_eq!(s.actions, vec!["work_stall_stop", "work_stall_wait"]);
        }
        other => panic!("unexpected event: {other:?}"),
    }
}

#[test]
fn p0_07_and_p1_08_user_message_checks_created_by_source_sender_and_inherited_input_roles() {
    let accepted_sys = json!({
        "seq": 20,
        "type": "input.accepted",
        "inputId": "inp-wake-1",
        "from": { "kind": "system" },
        "mode": "followup",
        "text": "Board owner wake"
    })
    .to_string();
    let (id, role_meta) = extract_inherited_input_role(&accepted_sys).unwrap();
    assert_eq!(id, "inp-wake-1");
    let roles_json = serde_json::to_string(&json!({ id: role_meta })).unwrap();

    let message = |seq: u64, id: &str, text: &str| {
        json!({
            "seq": seq,
            "type": "item.completed",
            "item": {
                "id": id,
                "messageId": id,
                "type": "user_message",
                "createdBy": "user",
                "creationSource": "web",
                "text": text,
                "attachments": []
            }
        })
    };
    let check = |line: &serde_json::Value, roles: Option<&str>, expected: ProjectedMessageRole| {
        let projected = classify_log_line(&line.to_string(), roles).unwrap();
        let human = expected == ProjectedMessageRole::Human;
        assert_eq!(
            projected.clears_assistant_streaming, human,
            "{line}, {roles:?}"
        );
        let ProjectedLogEvent::ItemCompleted {
            item:
                ProjectedTurnItem::UserMessage {
                    role,
                    is_human,
                    channel_source,
                    ..
                },
            ..
        } = projected.event
        else {
            panic!("expected a completed user message for {line}");
        };
        assert_eq!(role, expected, "{line}, {roles:?}");
        assert_eq!(is_human, human, "{line}, {roles:?}");
        channel_source
    };

    let mut wake = message(21, "inp-wake-1", "Board owner wake");
    wake["runId"] = json!("run-2");
    let source = check(&wake, Some(&roles_json), ProjectedMessageRole::System);
    assert_eq!(source.as_deref(), Some("system"));

    let child = message(22, "inp-child", "Child reported back");
    let child_roles = json!({ "inp-child": "child" }).to_string();
    check(&child, Some(&child_roles), ProjectedMessageRole::Agent);

    let mut sender = message(23, "msg-agent", "Injected by parent thread");
    sender["item"]["senderThreadId"] = json!("thr_parent_1");
    check(&sender, None, ProjectedMessageRole::Agent);

    let channel = message(24, "inp-ch", "Hello from channel");
    for chan in ["user", "slack", "discord", "telegram", "sidecar"] {
        let roles = json!({ "inp-ch": chan }).to_string();
        check(&channel, Some(&roles), ProjectedMessageRole::Human);
    }
}

#[test]
fn p0_09_and_p1_10_all_21_turn_item_body_variants_and_output_meta_projected() {
    let variants = [
        json!({"type":"user_message","id":"1","messageId":"m1","createdBy":"user","creationSource":"mobile","text":"hi","attachments":[]}),
        json!({"type":"assistant_message","id":"2","messageId":"m2","phase":"partial_answer","text":"draft","streaming":false}),
        json!({"type":"reasoning","id":"3","text":"thinking","streaming":false}),
        json!({"type":"proposed_plan","id":"4","planId":"p1","markdown":"# Plan","streaming":false}),
        json!({"type":"todo_list","id":"5","planId":"p1","steps":[{"id":"s1","text":"a","status":"completed"},{"id":"s2","text":"b","status":"pending"}]}),
        json!({"type":"user_input_request","id":"6","requestId":"r1","questions":[{"id":"q1","header":"H","question":"Q?","allowCustomAnswer":true,"options":[]}]}),
        json!({"type":"approval_request","id":"7","requestId":"r2","requestKind":"file-change","options":[{"decision":"acceptAlways","label":"Always"}]}),
        json!({"type":"file_change","id":"8","fileName":"a.rs","additions":5,"deletions":2,"patchOmitted":true}),
        json!({"type":"command_execution","id":"9","input":"cargo test","outputOmitted":true,"exitCode":0}),
        json!({"type":"web_search","id":"10","patterns":["rust"],"results":[{"title":"t"}]}),
        json!({"type":"file_search","id":"11","pattern":"*.rs","results":[{"fileName":"lib.rs"}]}),
        json!({"type":"checkpoint","id":"12","checkpointId":"cp1","scopeId":"sc1","files":[]}),
        json!({"type":"thread_created","id":"13","targetThreadId":"thr_2","targetProviderInstanceId":"pi1","targetModel":"gpt","targetMachine":{"nodeId":"machine-b","name":"B"}}),
        json!({"type":"dynamic_tool","id":"14","toolName":"html.render","input":{},"outputOmitted":true,"outputMeta":{"artifact":{"artifactId":"art_1","version":1,"kind":"html","title":"Chart"},"htmlRender":{"attachmentId":"att_1","title":"Chart","mode":"inline"},"goatMcpApp":{"attachmentId":"att_2","server":"srv","tool":"t","resourceUri":"ui://app"}}}),
        json!({"type":"compaction","id":"15","driver":"codex","summary":"compacted","beforeTokenCount":1000,"afterTokenCount":200}),
        json!({"type":"handoff","id":"16","contextHandoffId":"h1","fromProviderInstanceIds":["p1"],"toProviderInstanceId":"p2","strategy":"full_thread_summary","handoffStatus":"ready"}),
        json!({"type":"system_notice","id":"17","message":"Notice text","severity":"warning"}),
        json!({"type":"error","id":"18","failure":{"class":"usage_limit","message":"Quota reached","retryable":true},"retry":{"attempt":2}}),
        json!({"type":"subagent","id":"19","subagentId":"sub1","origin":"provider_native","driver":"codex","providerInstanceId":"p1","prompt":"Inspect tests","progress":"Running","result":"Done"}),
        json!({"type":"screen_cell","id":"20","cellStatus":"ok","action":"click","engine":"chrome","durationMs":120,"images":[{},{}]}),
        json!({"type":"workspace_preparation","id":"21","error":"Hook unapproved","canRetry":true,"reason":"worktree_hook","setupScriptApproval":{"name":"post-checkout","command":".git/hooks/post-checkout","digest":"abc"}}),
    ];

    let mut tags = std::collections::BTreeSet::new();
    for item_val in &variants {
        let tag = item_val["type"].as_str().unwrap();
        assert!(tags.insert(tag), "duplicate variant {tag}");
        let line =
            json!({ "seq": 1, "type": "item.completed", "runId": "run-1", "item": item_val })
                .to_string();
        let projected = classify_log_line(&line, None).unwrap();
        let ProjectedLogEvent::ItemCompleted { item, .. } = projected.event else {
            panic!("expected ItemCompleted for {tag}");
        };
        assert!(
            !matches!(item, ProjectedTurnItem::Unknown { .. }),
            "variant {tag} fell back to Unknown!"
        );

        if tag == "dynamic_tool" {
            match &item {
                ProjectedTurnItem::DynamicTool {
                    output_omitted,
                    output_meta,
                    ..
                } => {
                    assert!(*output_omitted);
                    let meta = output_meta
                        .as_ref()
                        .expect("P1-10 outputMeta must be preserved");
                    assert_eq!(meta.artifact_id.as_deref(), Some("art_1"));
                    assert_eq!(meta.html_render_attachment_id.as_deref(), Some("att_1"));
                    assert_eq!(meta.mcp_app_attachment_id.as_deref(), Some("att_2"));
                    assert_eq!(meta.mcp_app_server.as_deref(), Some("srv"));
                }
                _ => unreachable!(),
            }
        }
        if tag == "assistant_message" {
            assert!(matches!(
                item,
                ProjectedTurnItem::AssistantMessage {
                    is_commentary_or_partial: true,
                    ..
                }
            ));
        }
        if tag == "subagent" {
            assert!(matches!(
                item,
                ProjectedTurnItem::Subagent { ref prompt, ref progress, ref result, .. }
                if prompt == "Inspect tests" && progress.as_deref() == Some("Running") && result.as_deref() == Some("Done")
            ));
        }
    }

    assert_eq!(tags.len(), 21);

    // Future unknown variant still produces a safe non-dropped summary
    let future_line = json!({
        "seq": 99,
        "type": "item.completed",
        "item": { "id": "future-1", "type": "future_widget_v9", "title": "Future preview" }
    })
    .to_string();
    let p_future = classify_log_line(&future_line, None).unwrap();
    assert!(matches!(
        p_future.event,
        ProjectedLogEvent::ItemCompleted {
            item: ProjectedTurnItem::Unknown { ref raw_type, ref summary },
            ..
        } if raw_type == "future_widget_v9" && summary == "Future preview"
    ));
}

#[test]
fn p1_06_p1_07_and_p1_11_requests_all_8_kinds_all_6_provider_kinds_and_outcomes() {
    // All 6 kebab-case ProviderRequestKinds; codex-hooks is non-approvable notice!
    for (rk, expect_approvable) in [
        ("command", true),
        ("file-read", true),
        ("file-change", true),
        ("mcp-elicitation", true),
        ("permission", true),
        ("codex-hooks", false),
    ] {
        let line = json!({
            "seq": 30,
            "type": "request.opened",
            "requestId": "req-1",
            "kind": "approval",
            "summary": "Check approval",
            "item": {
                "id": "it-1",
                "type": "approval_request",
                "requestId": "req-1",
                "requestKind": rk,
                "options": [
                    { "decision": "accept", "label": "Allow" },
                    { "decision": "acceptAlways", "label": "Always allow" }
                ]
            }
        })
        .to_string();
        let p = classify_log_line(&line, None).unwrap();
        let ProjectedLogEvent::RequestOpened { request } = p.event else {
            panic!("expected RequestOpened");
        };
        assert_eq!(request.approvable, expect_approvable, "rk={rk}");
        assert!(request.supports_accept_always);
        assert_eq!(
            request.provider_request_kind.as_ref().map(|k| k.as_wire()),
            Some(rk)
        );
        if rk == "codex-hooks" {
            assert_eq!(
                request.interaction,
                ProjectedRequestInteraction::CodexHooksNotice
            );
            assert!(request.is_notice_only);
        }
    }

    // Secret, Handoff (with tagged target["kind"]), Resend, UsageLimit, Question (allowCustomAnswer), Decision
    let handoff_line = json!({
        "seq": 31,
        "type": "request.opened",
        "requestId": "req-ho",
        "kind": "handoff",
        "summary": "Finish sign-in",
        "handoff": {
            "title": "Finish a step in Sign in",
            "location": "The agent's browser tab",
            "target": { "kind": "browser", "tabId": "tab-42" }
        }
    })
    .to_string();
    let p_ho = classify_log_line(&handoff_line, None).unwrap();
    let ProjectedLogEvent::RequestOpened { request: ho_req } = p_ho.event else {
        panic!("expected RequestOpened");
    };
    assert!(!ho_req.approvable);
    assert_eq!(
        ho_req.interaction,
        ProjectedRequestInteraction::HandoffTakeOver
    );
    let ho = ho_req.handoff.unwrap();
    assert_eq!(ho.target.kind, "browser");
    assert_eq!(ho.target.target_id.as_deref(), Some("tab-42"));

    for (kind, expected_interaction) in [
        ("secret", ProjectedRequestInteraction::SecretInput),
        ("resend", ProjectedRequestInteraction::ResendOrDrop),
        ("usage_limit", ProjectedRequestInteraction::UsageLimitNotice),
        ("signin", ProjectedRequestInteraction::SigninNotice),
        ("decision", ProjectedRequestInteraction::DecisionChoices),
        ("question", ProjectedRequestInteraction::QuestionForm),
    ] {
        let line = json!({
            "seq": 32,
            "type": "request.opened",
            "requestId": format!("req-{kind}"),
            "kind": kind,
            "summary": "Summary"
        })
        .to_string();
        let p = classify_log_line(&line, None).unwrap();
        let ProjectedLogEvent::RequestOpened { request } = p.event else {
            panic!("expected RequestOpened");
        };
        assert!(!request.approvable, "kind {kind} must NOT be Approve/Deny");
        assert_eq!(request.interaction, expected_interaction);
    }

    use ProjectedRequestResolutionState as State;
    for (outcome, expected_state, opt_id) in [
        ("withdrawn", State::Withdrawn, None),
        ("dropped", State::Dropped, None),
        ("saved", State::Saved, None),
        ("resend", State::Resent, None),
        ("decided", State::Decided, Some("opt-b")),
        ("acceptAlways", State::Approved, None),
    ] {
        let mut payload = json!({
            "seq": 33,
            "type": "request.resolved",
            "requestId": "req-x",
            "outcome": outcome,
        });
        if let Some(opt) = opt_id {
            payload["optionId"] = json!(opt);
        }
        let p = classify_log_line(&payload.to_string(), None).unwrap();
        let ProjectedLogEvent::RequestResolved { resolution } = p.event else {
            panic!("expected RequestResolved");
        };
        assert_eq!(resolution.state, expected_state);
        assert!(resolution.closes_pending);
        assert_eq!(resolution.option_id.as_deref(), opt_id);
        assert_eq!(resolution.accept_always, outcome == "acceptAlways");
    }

    // P1-11: Real DecisionItem shapes (local pending, direct pending.questions, source=decision, truncated, codex-hooks, remote synthesized)
    let real_pending = json!({
        "id": "pending:thr-worker-1:req-7",
        "source": "pending_request",
        "kind": "question",
        "from": { "threadId": "thr-worker-1" },
        "title": "Pick release channel",
        "context": "Details",
        "status": "open",
        "pending": {
            "threadId": "thr-worker-1",
            "requestId": "req-7",
            "questions": [{
                "id": "q1",
                "header": "Channel",
                "question": "Which channel?",
                "allowCustomAnswer": true,
                "options": []
            }]
        }
    })
    .to_string();
    let p_item = project_inbox_item(&real_pending).unwrap();
    assert_eq!(p_item.thread_id.as_deref(), Some("thr-worker-1"));
    assert_eq!(p_item.request_id.as_deref(), Some("req-7"));
    assert_eq!(p_item.summary, "Pick release channel");
    assert!(p_item.allow_custom_answer);
    assert!(p_item.is_live_answerable);
    assert!(!p_item.should_open_thread_instead);

    // Truncated DecisionItem MUST open thread instead of answering from inbox
    let truncated_item = json!({
        "id": "dec-1",
        "source": "decision",
        "from": { "threadId": "thr-1" },
        "title": "Approve architecture",
        "status": "open",
        "truncated": true
    })
    .to_string();
    let p_trunc = project_inbox_item(&truncated_item).unwrap();
    assert_eq!(p_trunc.kind, ProjectedRequestKind::Decision);
    assert_eq!(p_trunc.thread_id.as_deref(), Some("thr-1"));
    assert!(!p_trunc.is_live_answerable);
    assert!(p_trunc.should_open_thread_instead);

    // Non-open status & codex-hooks approval notice are NOT live-answerable
    let closed_item = json!({
        "id": "dec-2",
        "source": "decision",
        "from": { "threadId": "thr-1" },
        "title": "Already answered",
        "status": "answered"
    })
    .to_string();
    assert!(!project_inbox_item(&closed_item).unwrap().is_live_answerable);

    let hooks_item = json!({
        "id": "pending:thr-1:req-h",
        "source": "pending_request",
        "kind": "approval",
        "from": { "threadId": "thr-1" },
        "title": "Hook trust review",
        "status": "open",
        "pending": {
            "threadId": "thr-1",
            "requestId": "req-h",
            "questions": [],
            "approval": { "kind": "codex-hooks", "prompt": "Review hook" }
        }
    })
    .to_string();
    assert!(!project_inbox_item(&hooks_item).unwrap().is_live_answerable);

    // Hub-synthesized remote inbox item (pending == null && dock == null) -> open thread instead!
    let remote_inbox = json!({
        "id": "pending:thr_1:remote-peer-approval",
        "source": "pending_request",
        "from": { "threadId": "thr_1" },
        "kind": "approval",
        "title": "Remote approval",
        "status": "open",
        "allowCustomAnswer": true,
        "handoff": {
            "title": "Finish",
            "location": "Desktop",
            "target": { "kind": "desktop", "controlId": "ctrl-1" }
        }
    })
    .to_string();
    let inbox = project_inbox_item(&remote_inbox).unwrap();
    assert_eq!(inbox.thread_id.as_deref(), Some("thr_1"));
    assert_eq!(inbox.summary, "Remote approval");
    assert!(!inbox.is_live_answerable);
    assert!(inbox.should_open_thread_instead);
    assert!(inbox.request_id.is_none());
    assert!(inbox.allow_custom_answer);
    assert_eq!(inbox.handoff_target_kind.as_deref(), Some("desktop"));
}

#[test]
fn p0_12_board_read_result_and_board_update_decode_principals_receipts_members_plan_resync_machine()
{
    let read_json = json!({
        "boardId": "brd_thr_1",
        "epoch": "ep-1",
        "highWater": 42,
        "retainedFromSeq": 1,
        "nextAfterSeq": 42,
        "more": false,
        "resolvedReceipts": [
            { "eventId": "ev-2", "memberId": "bmb-1", "state": "resolved", "at": "2026-12-20T12:00:00Z" }
        ],
        "events": [
            {
                "boardId": "brd_thr_1",
                "epoch": "ep-1",
                "seq": 1,
                "eventId": "ev-1",
                "author": { "kind": "person" },
                "kind": "instruction",
                "text": "Start",
                "rootEventId": "ev-1",
                "hop": 0,
                "createdAt": "2026-12-20T11:00:00Z"
            },
            {
                "boardId": "brd_thr_1",
                "epoch": "ep-1",
                "seq": 2,
                "eventId": "ev-2",
                "author": { "kind": "member", "memberId": "bmb-worker-1" },
                "kind": "blocked",
                "text": "Need decision",
                "rootEventId": "ev-1",
                "hop": 1,
                "provenance": { "kind": "trusted" },
                "createdAt": "2026-12-20T11:05:00Z"
            },
            {
                "boardId": "brd_thr_1",
                "epoch": "ep-1",
                "seq": 3,
                "eventId": "ev-3",
                "author": { "kind": "system" },
                "kind": "system",
                "text": "Member left",
                "rootEventId": "ev-3",
                "hop": 0,
                "provenance": { "kind": "untrusted_data", "source": "webhook" },
                "createdAt": "2026-12-20T11:10:00Z",
                "system": { "type": "member_left", "memberId": "bmb-worker-1", "membershipGeneration": 1 }
            }
        ],
        "members": [
            {
                "memberId": "bmb-worker-1",
                "threadKey": "thr_w1",
                "origin": "explicit_join",
                "membershipGeneration": 1,
                "joinedAtSeq": 1,
                "active": false,
                "muted": true,
                "lastReadSeq": 2,
                "trustPartition": "personal",
                "alias": "worker-1"
            }
        ]
    })
    .to_string();

    let res = project_board_read_result(&read_json).unwrap();
    assert_eq!(res.events.len(), 3);
    assert_eq!(res.events[0].author, ProjectedBoardPrincipal::Person);
    assert!(!res.events[0].is_resolved);
    assert_eq!(
        res.events[1].author,
        ProjectedBoardPrincipal::Member {
            member_id: "bmb-worker-1".into()
        }
    );
    assert_eq!(res.events[1].kind, "blocked");
    assert!(res.events[1].is_resolved);
    assert_eq!(res.events[2].author, ProjectedBoardPrincipal::System);
    assert_eq!(
        res.events[2].system_change_type.as_deref(),
        Some("member_left")
    );
    let sources: Vec<_> = res
        .events
        .iter()
        .map(|e| e.untrusted_source.as_deref())
        .collect();
    assert_eq!(sources, [Some(""), None, Some("webhook")]);
    assert_eq!(res.members.len(), 1);
    assert!(!res.members[0].active);
    assert!(res.members[0].muted);

    // Top-level boardId preserved on Member board_update (where inner update has no boardId!)
    let member_frame = json!({
        "type": "board_update",
        "boardId": "brd_thr_owner_1",
        "update": {
            "type": "member",
            "membership": {
                "memberId": "bmb_w1",
                "threadKey": "thr_w1",
                "origin": "explicit_join",
                "membershipGeneration": 2,
                "joinedAtSeq": 13,
                "active": true,
                "lastReadSeq": 14,
                "trustPartition": "personal"
            }
        }
    })
    .to_string();
    let p_member = project_board_update(&member_frame).unwrap();
    assert_eq!(p_member.board_id.as_deref(), Some("brd_thr_owner_1"));

    // Remote board_update: Plan, Channels, Resync with machine preserved!
    let plan_frame = json!({
        "type": "board_update",
        "boardId": "brd_thr_1",
        "machine": { "nodeId": "550e8400-e29b-41d4-a716-446655440000", "name": "Studio" },
        "update": {
            "type": "plan",
            "plan": {
                "boardId": "brd_thr_1",
                "revision": 4,
                "goal": { "title": "Ship fix", "line": "All tests green" },
                "outcomes": [{ "id": "o1", "text": "Routing fixed", "channel": "main", "members": ["bmb-1"] }]
            }
        }
    })
    .to_string();
    let p_plan = project_board_update(&plan_frame).unwrap();
    assert_eq!(p_plan.board_id.as_deref(), Some("brd_thr_1"));
    assert_eq!(
        p_plan.machine.as_ref().map(|m| m.node_id.as_str()),
        Some("550e8400-e29b-41d4-a716-446655440000")
    );
    assert!(matches!(
        p_plan.update,
        ProjectedBoardUpdateKind::Plan { ref plan }
        if plan.revision == 4 && plan.goal_title.as_deref() == Some("Ship fix") && plan.outcomes.len() == 1
    ));

    let resync_frame = json!({
        "type": "board_update",
        "subId": "sub-b1",
        "update": {
            "type": "resync",
            "boardId": "brd_thr_1",
            "error": { "code": "cursor_compacted", "retainedFromSeq": 50, "currentEpoch": "ep-2" }
        }
    })
    .to_string();
    let p_resync = project_board_update(&resync_frame).unwrap();
    assert!(matches!(
        p_resync.update,
        ProjectedBoardUpdateKind::Resync {
            requires_full_reload: true,
            retained_from_seq: Some(50),
            ref current_epoch,
            ..
        } if current_epoch.as_deref() == Some("ep-2")
    ));

    // A bare update, as the apps wrap one part of a board answer.
    let summary = json!({ "type": "summary", "summary": {
        "boardId": "brd_thr_1", "ownerThreadId": "thr_1", "epoch": "ep-1", "highWater": 9,
        "activeMemberCount": 2, "readOnly": true, "tombstoned": false
    } });
    let projected =
        serde_json::to_value(project_board_update(&summary.to_string()).unwrap()).unwrap();
    assert_eq!(projected["boardId"], "brd_thr_1");
    assert_eq!(
        projected["update"],
        json!({
            "updateType": "summary", "board_id": "brd_thr_1", "owner_thread_id": "thr_1", "epoch": "ep-1", "high_water": 9,
            "active_member_count": 2, "read_only": true, "tombstoned": false
        })
    );
    let unknown_provenance = json!({ "type": "event", "event": {
        "boardId": "brd_thr_1", "eventId": "ev-9", "provenance": { "kind": "relayed" }
    } });
    assert!(matches!(
        project_board_update(&unknown_provenance.to_string()).unwrap().update,
        ProjectedBoardUpdateKind::Event { event } if event.untrusted_source.as_deref() == Some("")
    ));
}

#[test]
fn p0_10_and_p0_11_thread_caught_up_and_inherited_history_pagination() {
    let inherited = json!({
        "status": "resolved",
        "segments": [],
        "nextCursor": {
            "v": 1,
            "threadId": "thr_parent_1",
            "epoch": "ep-parent",
            "lineageHash": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "segment": 0,
            "through": 42
        }
    });
    let caught_up_json = json!({
        "type": "thread_caught_up",
        "machine": { "nodeId": "550e8400-e29b-41d4-a716-446655440000", "name": "Hub" },
        "subId": "sub-1",
        "threadId": "thr_fork_1",
        "cursor": { "epoch": "ep-fork", "seq": 5 },
        "replayRule": 1,
        "card": { "kind": "bot", "botId": "goat" },
        "fold": { "activeRunId": null },
        "foldedTurns": [
            { "turnIndex": 0, "runId": "run-1", "fromSeq": 1, "toSeq": 4, "omittedItems": 3, "omittedBytes": 2048, "durationMs": 500 }
        ],
        "nativeAgents": [
            {
                "driver": { "acpRegistry": { "agentId": "claude-code-acp" } },
                "subagentId": "sa-acp-1",
                "runId": "run-1",
                "status": "running",
                "title": "Code Reviewer"
            },
            {
                "driver": "codex",
                "subagentId": "sa-codex-1",
                "runId": "run-1",
                "status": "completed"
            }
        ],
        "inheritedHistory": inherited
    })
    .to_string();

    let caught = project_thread_caught_up(&caught_up_json).unwrap();
    assert_eq!(caught.folded_turns.len(), 1);
    assert_eq!(caught.folded_turns[0].omitted_items, 3);
    assert_eq!(caught.native_agents.len(), 2);
    assert_eq!(caught.native_agents[0].driver.driver_kind, "acpRegistry");
    assert_eq!(
        caught.native_agents[0].driver.acp_agent_id.as_deref(),
        Some("claude-code-acp")
    );
    assert_eq!(
        caught.native_agents[0].driver.display_id,
        "acpRegistry:claude-code-acp"
    );
    assert_eq!(caught.native_agents[1].driver.display_id, "codex");
    assert!(caught.has_card);
    assert!(caught.has_fold);
    assert_eq!(caught.card_thread_kind.as_deref(), Some("bot"));

    // Pagination when oldest_seq == 1 MUST STILL traverse inheritedHistory.nextCursor!
    let inherited_json = inherited.to_string();
    let page_at_1 = compute_history_pagination_state(Some(1), Some(&inherited_json)).unwrap();
    assert!(page_at_1.has_more);
    assert!(!page_at_1.has_more_local);
    assert!(page_at_1.has_more_inherited);
    assert!(matches!(
        page_at_1.next_action,
        PaginationNextAction::ReadInheritedCursor { .. }
    ));

    // When oldest_seq > 1, local pages are fetched first
    let page_at_10 = compute_history_pagination_state(Some(10), Some(&inherited_json)).unwrap();
    assert!(page_at_10.has_more);
    assert!(page_at_10.has_more_local);
    assert_eq!(
        page_at_10.next_action,
        PaginationNextAction::ReadLocalBefore { before_seq: 10 }
    );

    // Exhausted only when oldest_seq <= 1 AND no inherited cursor / pending status
    let resolved_done = json!({ "status": "resolved", "segments": [] }).to_string();
    let exhausted = compute_history_pagination_state(Some(1), Some(&resolved_done)).unwrap();
    assert!(!exhausted.has_more);
    assert_eq!(exhausted.next_action, PaginationNextAction::Exhausted);
}

#[test]
fn p1_3_approval_request_exact_survives_projection_and_legacy_omitted_fails_closed() {
    let completed = json!({
        "seq": 10,
        "type": "item.completed",
        "runId": "run-1",
        "item": {
            "id": "it-appr",
            "type": "approval_request",
            "requestId": "req-appr",
            "requestKind": "command",
            "prompt": "cargo test",
            "reason": "run suite",
            "options": [{ "decision": "accept", "label": "Allow" }]
        }
    });
    let opened = json!({
        "seq": 11,
        "type": "request.opened",
        "requestId": "req-inline",
        "kind": "approval",
        "summary": "echo hi",
        "item": {
            "id": "it-inline",
            "type": "approval_request",
            "requestId": "req-inline",
            "requestKind": "command",
            "prompt": "echo hi"
        }
    });
    for (line, field) in [(completed, "item"), (opened, "request")] {
        for (exact, want) in [(Some(true), true), (Some(false), false), (None, false)] {
            let mut input = line.clone();
            if let Some(value) = exact {
                input["item"]["exact"] = json!(value);
            }
            let projected = classify_log_line(&input.to_string(), None).unwrap();
            let val = serde_json::to_value(projected).unwrap();
            assert_eq!(
                val["event"][field]["exact"],
                json!(want),
                "{input} -> {val}"
            );
        }
    }

    // A present pending.item is authoritative even when only pending.approval sets exact.
    for (id, source, want) in [("req-1", "item", true), ("req-2", "approval", false)] {
        let mut inbox = json!({
            "id": format!("pending:thr-1:{id}"),
            "source": "pending_request",
            "kind": "approval",
            "status": "open",
            "title": "cargo test",
            "pending": {
                "threadId": "thr-1",
                "requestId": id,
                "approval": { "kind": "command", "prompt": "cargo test" },
                "item": { "type": "approval_request" }
            }
        });
        inbox["pending"][source]["exact"] = json!(true);
        let projected = project_inbox_item(&inbox.to_string()).unwrap();
        assert_eq!(
            serde_json::to_value(projected).unwrap()["exact"],
            json!(want),
            "{inbox}"
        );
    }
}
