//! The last part of `apps/engine-helper/test/opencode2-session.test.ts`: steers taken back from the
//! durable inbox, subagents and their approvals, shutdown, recovery wakes, admission limits, the
//! first-message preamble and native image attachments.

use std::time::Duration;

use goat2_contracts::{ChatAttachment, ChatAttachmentType, InputId, RequestOutcome, RuntimeMode};
use goat2_engine_api::Instructions;
use serde_json::{Value, json};

use super::fake::{Fake, input, instant, params, settings, settings_mode, tick, with_mcp};
use super::session_more_tests::*;
use super::session_tests::{answer, answered, me, open, status, steer_status, turn_id};
use crate::seam::{Backend, Input, StartParams};
use crate::v2::test_support::RecordingSink;
use crate::v2::timing::delay;

#[tokio::test]
async fn an_accepted_steer_left_unread_when_the_turn_fails_is_taken_back_before_the_next_prompt() {
    let fake = Fake::new().await;
    let (sink, session) = open(&fake).await;
    let turn = turn_id(&session.start_turn(input("i", "hold"), settings()).await);
    tick().await;
    fake.emit("session.execution.started", json!({"sessionID": me()}));
    tick().await;
    assert_eq!(
        steer_status(&session.steer(&turn, input("s", "steer")).await),
        "accepted"
    );
    tick().await;
    let steer = fake.calls_of("session.prompt").last().unwrap()["id"].clone();
    fake.emit(
        "session.execution.failed",
        json!({"sessionID": me(), "error": {"type": "unknown", "message": "synthetic"}}),
    );
    assert!(sink.wait_until(|s| s.finished().len() == 1).await);
    assert!(sink.count(|e| e["type"] == "steer_updated" && e["status"]["type"] == "cancelled") > 0);
    assert_eq!(
        status(&session.start_turn(input("n", "next"), settings()).await),
        "accepted"
    );
    let cancel = fake
        .index(|m, i| m == "session.inbox.cancel" && i["inboxID"] == steer)
        .unwrap();
    let prompt = fake.last_index(|m, _| m == "session.prompt").unwrap();
    assert!(cancel < prompt);
    session.shutdown().await;
}

#[tokio::test]
async fn resume_takes_back_goat_steers_left_in_the_durable_inbox() {
    let fake = Fake::new().await;
    fake.with(|st| {
        st.inbox.insert(
            "session-v2".into(),
            vec![
                json!({"id": "msg_goat2_steer_left"}),
                json!({"id": "msg_t3_steer_left"}),
                json!({"id": "msg_external_user"}),
            ],
        );
    });
    let resume = StartParams {
        resume: Some("session-v2".into()),
        ..params()
    };
    let session = fake
        .start(resume.clone(), RecordingSink::new(), delay())
        .await
        .unwrap();
    let cancels: Vec<Value> = fake
        .calls_of("session.inbox.cancel")
        .iter()
        .map(|i| i["inboxID"].clone())
        .collect();
    // The second id is one an earlier GOAT 2 build wrote.
    assert_eq!(
        cancels,
        [json!("msg_goat2_steer_left"), json!("msg_t3_steer_left")]
    );
    session.shutdown().await;
    let failing = Fake::new().await;
    failing.with(|st| {
        st.inbox.insert(
            "session-v2".into(),
            vec![json!({"id": "msg_goat2_steer_left"})],
        );
        st.cancel_failure = true;
    });
    let error = failing
        .start(resume, RecordingSink::new(), delay())
        .await
        .err()
        .expect("refused");
    assert!(
        error.to_string().contains("initialization failed"),
        "{error}"
    );
    assert!(failing.count("close") >= 1);
}

#[tokio::test]
async fn an_uncertain_steer_is_cancelled_before_any_later_prompt_and_cancellation_failure_blocks_it()
 {
    let fake = Fake::new().await;
    let (sink, session) = open(&fake).await;
    let turn = turn_id(&session.start_turn(input("i", "hold"), settings()).await);
    tick().await;
    fake.with(|st| st.prompt_error = Some((500, json!({"message": "synthetic connection reset"}))));
    assert_eq!(
        steer_status(&session.steer(&turn, input("s", "steer")).await),
        "unknown"
    );
    fake.with(|st| st.prompt_error = None);
    fake.emit("session.execution.succeeded", json!({"sessionID": me()}));
    assert!(sink.wait_until(|s| s.finished().len() == 1).await);
    let before = fake.count("session.prompt");
    fake.with(|st| st.cancel_failure = true);
    match session.start_turn(input("n", "next"), settings()).await {
        goat2_engine_api::TurnStartResult::Declined { reason } => assert!(
            reason.contains("cancel an uncertain earlier steer"),
            "{reason}"
        ),
        other => panic!("{other:?}"),
    }
    assert_eq!(fake.count("session.prompt"), before);
    fake.with(|st| st.cancel_failure = false);
    assert_eq!(
        status(&session.start_turn(input("n", "next"), settings()).await),
        "accepted"
    );
    let cancel = fake.last_index(|m, _| m == "session.inbox.cancel").unwrap();
    let prompt = fake.last_index(|m, _| m == "session.prompt").unwrap();
    assert!(cancel < prompt);
    session.shutdown().await;
}

#[tokio::test]
async fn native_subagent_lifecycle_keeps_one_identity_and_projects_its_terminal_result() {
    let fake = Fake::new().await;
    let (sink, session) = open(&fake).await;
    assert_eq!(
        status(&session.start_turn(input("i", "hold"), settings()).await),
        "accepted"
    );
    tick().await;
    fake.emit(
        "session.tool.input.started",
        json!({"sessionID": me(), "assistantMessageID": "m", "id": "task", "name": "subagent"}),
    );
    fake.emit("session.tool.called", json!({"sessionID": me(), "assistantMessageID": "m", "id": "task", "input": {"prompt": "inspect", "description": "Research"}, "executed": true}));
    fake.emit("session.tool.progress", json!({"sessionID": me(), "assistantMessageID": "m", "id": "task", "metadata": {"sessionID": "child"}}));
    fake.emit("session.execution.succeeded", json!({"sessionID": "child"}));
    fake.emit("session.tool.success", json!({"sessionID": me(), "assistantMessageID": "m", "id": "task", "executed": true, "content": [{"type": "text", "text": "result"}], "metadata": {"sessionID": "child"}}));
    fake.emit("session.execution.succeeded", json!({"sessionID": me()}));
    assert!(sink.wait_until(|s| !s.finished().is_empty()).await);
    let states: Vec<(Value, Value)> = sink
        .of("subagent_update")
        .iter()
        .map(|e| (e["subagentId"].clone(), e["status"].clone()))
        .collect();
    assert!(
        states.contains(&(json!("task"), json!("running"))),
        "{states:?}"
    );
    assert!(
        states.contains(&(json!("task"), json!("completed"))),
        "{states:?}"
    );
    let result = sink
        .of("item_completed")
        .into_iter()
        .find(|e| e["item"]["type"] == "subagent")
        .unwrap();
    assert_eq!(
        (
            result["item"]["subagentId"].clone(),
            result["item"]["result"].clone()
        ),
        (json!("task"), json!("result"))
    );
    session.shutdown().await;
}

#[tokio::test]
async fn a_background_child_result_is_held_for_a_continuation_after_the_parent_finishes() {
    let fake = Fake::new().await;
    let (sink, session) = open(&fake).await;
    assert_eq!(
        status(&session.start_turn(input("i", "hold"), settings()).await),
        "accepted"
    );
    tick().await;
    fake.emit(
        "session.tool.input.started",
        json!({"sessionID": me(), "assistantMessageID": "m", "id": "task", "name": "subagent"}),
    );
    fake.emit("session.tool.called", json!({"sessionID": me(), "assistantMessageID": "m", "id": "task", "input": {"prompt": "inspect", "background": true}, "executed": true}));
    fake.emit("session.tool.success", json!({"sessionID": me(), "assistantMessageID": "m", "id": "task", "executed": true, "content": [{"type": "text", "text": "started"}], "metadata": {"sessionID": "child", "status": "running"}}));
    fake.emit("session.execution.succeeded", json!({"sessionID": me()}));
    assert!(sink.wait_until(|s| s.finished() == ["done"]).await);
    fake.emit("session.execution.succeeded", json!({"sessionID": "child"}));
    fake.emit("session.execution.started", json!({"sessionID": me()}));
    fake.emit("session.text.delta", json!({"sessionID": me(), "assistantMessageID": "result", "ordinal": 0, "delta": "child result"}));
    fake.emit("session.execution.succeeded", json!({"sessionID": me()}));
    assert!(
        sink.wait_until(|s| !s.of("continuation_requested").is_empty())
            .await
    );
    let offer = sink.of("continuation_requested")[0].clone();
    let key = offer["key"].as_str().unwrap();
    assert_eq!(
        status(
            &session
                .start_continuation("missing", Vec::new(), settings())
                .await
        ),
        "declined"
    );
    assert_eq!(
        status(
            &session
                .start_continuation(
                    key,
                    input("wake", offer["text"].as_str().unwrap()),
                    settings()
                )
                .await
        ),
        "accepted"
    );
    assert!(
        sink.wait_until(|s| s.texts().contains(&"child result".to_owned()))
            .await
    );
    assert_eq!(
        status(
            &session
                .start_continuation(key, Vec::new(), settings())
                .await
        ),
        "declined"
    );
    assert!(sink.failures().is_empty(), "{:?}", sink.failures());
    session.shutdown().await;
}

#[tokio::test]
async fn maps_native_todo_tool_output_and_rejects_an_unmatched_tool_result() {
    for malformed in [false, true] {
        let fake = Fake::new().await;
        let (sink, session) = open(&fake).await;
        assert_eq!(
            status(&session.start_turn(input("i", "hold"), settings()).await),
            "accepted"
        );
        tick().await;
        if !malformed {
            fake.emit("session.tool.input.started", json!({"sessionID": me(), "assistantMessageID": "m", "id": "todo", "name": "todowrite"}));
            fake.emit("session.tool.called", json!({"sessionID": me(), "assistantMessageID": "m", "id": "todo", "input": {}, "executed": true}));
        }
        fake.emit("session.tool.success", json!({"sessionID": me(), "assistantMessageID": "m", "id": "todo", "executed": true, "content": [{"type": "text", "text": "saved"}], "metadata": {"todos": [{"content": "first", "status": "in_progress"}, {"content": "skip", "status": "cancelled"}, {"content": "done", "status": "completed"}]}}));
        if malformed {
            assert!(sink.wait_until(|s| !s.failures().is_empty()).await);
            assert_eq!(
                sink.failures(),
                ["OpenCode 2 tool event has no matching start"]
            );
        } else {
            assert!(
                sink.wait_until(|s| s
                    .count(|e| e["type"] == "item_completed" && e["item"]["type"] == "todo_list")
                    == 1)
                    .await
            );
            let todo = sink
                .of("item_completed")
                .into_iter()
                .find(|e| e["item"]["type"] == "todo_list")
                .unwrap();
            let steps: Vec<(Value, Value)> = todo["item"]["steps"]
                .as_array()
                .unwrap()
                .iter()
                .map(|s| (s["text"].clone(), s["status"].clone()))
                .collect();
            assert_eq!(
                steps,
                [
                    (json!("first"), json!("running")),
                    (json!("done"), json!("completed"))
                ]
            );
            assert_eq!(todo["item"]["planId"], format!("{}:todo", me()));
        }
        session.shutdown().await;
    }
}

#[tokio::test]
async fn shutdown_during_preparation_does_not_perform_later_mcp_or_prompt_work() {
    for phase in ["active", "update"] {
        let fake = Fake::new().await;
        let session = fake
            .start(with_mcp(params()), RecordingSink::new(), delay())
            .await
            .unwrap();
        let barrier = fake.hold(phase);
        let starting = spawn_turn(
            &session,
            input("i", "hello"),
            settings_mode(RuntimeMode::ApprovalRequired),
        );
        barrier.reached().await;
        session.shutdown().await;
        barrier.release();
        assert_eq!(status(&starting.await.unwrap()), "declined", "{phase}");
        assert_eq!(
            fake.count("mcp.add") + fake.count("session.prompt"),
            0,
            "{phase}"
        );
    }
}

#[tokio::test]
async fn child_approval_grants_stay_scoped_to_the_child_and_duplicate_replies_are_rejected() {
    let fake = Fake::new().await;
    let sink = RecordingSink::new();
    let start = StartParams {
        settings: settings_mode(RuntimeMode::ApprovalRequired),
        ..params()
    };
    let session = fake.start(start, sink.clone(), delay()).await.unwrap();
    assert_eq!(
        status(
            &session
                .start_turn(
                    input("i", "hold"),
                    settings_mode(RuntimeMode::ApprovalRequired)
                )
                .await
        ),
        "accepted"
    );
    tick().await;
    fake.emit(
        "session.created",
        json!({"sessionID": "child", "parentID": me()}),
    );
    fake.emit("permission.asked", json!({"id": "p-child", "sessionID": "child", "action": "shell", "resources": ["child-only"], "save": ["child-only"]}));
    assert!(
        sink.wait_until(|s| !s.of("request_opened").is_empty())
            .await
    );
    let gate = fake.hold("reply");
    let first = tokio::spawn({
        let inner = session.inner.clone();
        async move {
            inner
                .answer_request("p-child", answer(RequestOutcome::AcceptForSession))
                .await
        }
    });
    gate.reached().await;
    let duplicate = session
        .answer_request("p-child", answer(RequestOutcome::Decline))
        .await
        .unwrap_err();
    assert!(
        duplicate.to_string().contains("already being answered"),
        "{duplicate}"
    );
    gate.release();
    first.await.unwrap().unwrap();
    session
        .set_config(settings_mode(RuntimeMode::AutoAcceptEdits))
        .await
        .unwrap();
    let updates = fake.calls_of("session.update");
    let child = updates.iter().find(|u| u["sessionID"] == "child").unwrap();
    assert!(
        child["permissions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["resource"] == "child-only" && r["effect"] == "allow")
    );
    let root = updates
        .iter()
        .rev()
        .find(|u| u["sessionID"] == me())
        .unwrap();
    assert!(
        !root["permissions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["resource"] == "child-only")
    );
    assert_eq!(fake.count("permission.reply"), 1);
    session.shutdown().await;
}

#[tokio::test]
async fn shutdown_closes_the_runtime_even_if_native_interruption_stalls() {
    let fake = Fake::new().await;
    let (sink, session) = open(&fake).await;
    assert_eq!(
        status(&session.start_turn(input("i", "hold"), settings()).await),
        "accepted"
    );
    tick().await;
    let gate = fake.hold_interrupt(None);
    let started = std::time::Instant::now();
    session.shutdown().await;
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "{:?}",
        started.elapsed()
    );
    assert!(fake.count("close") >= 1);
    assert_eq!(sink.finished(), ["interrupted"]);
    assert!(
        sink.logs()
            .iter()
            .any(|(_, m)| m == "OpenCode 2 pre-close shutdown cleanup timed out")
    );
    gate.release();
}

#[tokio::test]
async fn reconnect_restores_and_closes_requests_for_owned_active_child_sessions() {
    let fake = Fake::new().await;
    let sink = RecordingSink::new();
    let session = fake.start(params(), sink.clone(), instant()).await.unwrap();
    assert_eq!(
        status(&session.start_turn(input("i", "hold"), settings()).await),
        "accepted"
    );
    tick().await;
    let prompt = fake.calls_of("session.prompt")[0]["id"].clone();
    fake.emit(
        "session.created",
        json!({"sessionID": "child", "parentID": me()}),
    );
    fake.emit(
        "permission.asked",
        json!({"id": "stale", "sessionID": "child", "action": "shell", "resources": ["*"]}),
    );
    assert!(
        sink.wait_until(|s| !s.of("request_opened").is_empty())
            .await
    );
    fake.with(|st| {
        st.active = serde_json::from_value(json!({me(): {"type": "running"}, "child": {"type": "running"}})).unwrap();
        st.history = vec![json!({"id": prompt, "type": "user", "text": "hold", "time": {"created": 1}})];
        st.requests = vec![json!({"id": "child-permission", "sessionID": "child", "action": "shell", "resources": ["*"]})];
        st.forms.insert("child".into(), vec![json!({"id": "child-form", "sessionID": "child", "title": "Question", "fields": [{"key": "answer", "type": "string"}]})]);
    });
    fake.break_stream();
    assert!(
        sink.wait_until(|s| s.of("request_opened").len() >= 3).await,
        "{:?}",
        sink.failures()
    );
    let opened: Vec<Value> = sink
        .of("request_opened")
        .iter()
        .map(|e| e["key"].clone())
        .collect();
    assert!(opened.contains(&json!("child-permission")) && opened.contains(&json!("child-form")));
    assert!(sink.count(|e| e["type"] == "request_closed" && e["key"] == "stale") == 1);
    session
        .answer_request("child-permission", answer(RequestOutcome::Accept))
        .await
        .unwrap();
    session
        .answer_request("child-form", answered("answer", "yes"))
        .await
        .unwrap();
    assert!(sink.failures().is_empty());
    session.shutdown().await;
}

#[tokio::test]
async fn recovery_finishes_the_parent_and_offers_a_later_background_wake() {
    let fake = Fake::new().await;
    let sink = RecordingSink::new();
    let session = fake.start(params(), sink.clone(), instant()).await.unwrap();
    assert_eq!(
        status(&session.start_turn(input("i", "hold"), settings()).await),
        "accepted"
    );
    tick().await;
    let prompt = fake.calls_of("session.prompt")[0]["id"].clone();
    fake.with(|st| {
        st.active = serde_json::from_value(json!({"child": {"type": "running"}})).unwrap();
        st.history = vec![
            json!({"id": "idle", "type": "idle", "outcome": "succeeded", "time": {"created": 3}}),
            json!({"id": "m", "type": "assistant", "time": {"created": 2, "streamed": 3}, "content": [{"type": "tool", "id": "task", "name": "subagent", "executed": true, "state": {"status": "completed", "input": {"prompt": "inspect", "background": true}, "content": [{"type": "text", "text": "started"}], "metadata": {"sessionID": "child", "status": "running"}}, "time": {"created": 2}}]}),
            json!({"id": prompt, "type": "user", "text": "hold", "time": {"created": 1}}),
        ];
    });
    fake.break_stream();
    assert!(
        sink.wait_until(|s| s.finished() == ["done"]).await,
        "{:?} {:?}",
        sink.failures(),
        sink.events()
    );
    let finished = sink.position(|e| e["type"] == "turn_finished").unwrap();
    let finished_turn = sink.events()[finished]["turnId"].clone();
    fake.emit("session.execution.succeeded", json!({"sessionID": "child"}));
    fake.emit("session.execution.started", json!({"sessionID": me()}));
    assert!(
        sink.wait_until(|s| !s.of("continuation_requested").is_empty())
            .await
    );
    assert!(
        sink.position(|e| e["type"] == "continuation_requested")
            .unwrap()
            > finished
    );
    assert!(
        sink.events()[finished + 1..]
            .iter()
            .all(|e| e.get("turnId").is_none_or(|t| *t != finished_turn))
    );
    assert!(sink.failures().is_empty());
    session.shutdown().await;
}

#[tokio::test]
async fn a_stalled_active_session_check_declines_before_sending_a_prompt() {
    let fake = Fake::new().await;
    let (_, session) = open(&fake).await;
    let gate = fake.hold("active");
    let result = session.start_turn(input("i", "hello"), settings()).await;
    match result {
        goat2_engine_api::TurnStartResult::Declined { reason } => {
            assert_eq!(reason, "OpenCode 2 active work could not be checked")
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(fake.count("session.prompt"), 0);
    gate.release();
    session.shutdown().await;
}

#[tokio::test]
async fn oversized_events_during_admission_fail_the_session_without_a_false_acceptance() {
    let fake = Fake::new().await;
    let (sink, session) = open(&fake).await;
    let gate = fake.hold("prompt");
    let starting = spawn_turn(&session, input("i", "hold"), settings());
    gate.reached().await;
    fake.emit("session.text.delta", json!({"sessionID": me(), "assistantMessageID": "m", "ordinal": 0, "delta": "x".repeat(4 * 1024 * 1024)}));
    assert_eq!(status(&starting.await.unwrap()), "unknown");
    assert_eq!(
        sink.failures(),
        ["OpenCode 2 admission event buffer exceeded its limit"]
    );
    assert!(sink.finished().is_empty());
    gate.release();
    session.shutdown().await;
}

#[tokio::test]
async fn a_first_compact_turn_does_not_consume_the_first_message_preamble() {
    let fake = Fake::new().await;
    let sink = RecordingSink::new();
    let instructions = Instructions {
        append_system_prompt: None,
        first_message_preamble: Some("REQUIRED-PREAMBLE".into()),
    };
    let session = fake
        .start(
            StartParams {
                instructions: Some(instructions),
                ..params()
            },
            sink.clone(),
            delay(),
        )
        .await
        .unwrap();
    assert_eq!(
        status(&session.start_turn(input("i", "/compact"), settings()).await),
        "accepted"
    );
    tick().await;
    fake.emit("session.execution.succeeded", json!({"sessionID": me()}));
    assert!(sink.wait_until(|s| s.finished().len() == 1).await);
    assert_eq!(
        status(&session.start_turn(input("j", "hello"), settings()).await),
        "accepted"
    );
    let prompt = fake.calls_of("session.prompt")[0].clone();
    assert!(
        prompt["text"]
            .as_str()
            .unwrap()
            .contains("REQUIRED-PREAMBLE")
    );
    session.shutdown().await;
}

#[tokio::test]
async fn start_and_steer_send_only_existing_native_images_while_preserving_attachment_notices() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("existing.png");
    std::fs::write(&file, "fixture").unwrap();
    let attachment = |id: &str, kind: ChatAttachmentType, name: &str, mime: &str| ChatAttachment {
        kind,
        id: id.into(),
        name: name.into(),
        mime_type: mime.into(),
        size_bytes: 7,
        blob: None,
        duration_ms: None,
        width: None,
        height: None,
    };
    let attachments = vec![
        (
            attachment(
                "existing",
                ChatAttachmentType::Image,
                "existing.png",
                "image/png",
            ),
            Some(file.clone()),
        ),
        (
            attachment(
                "missing",
                ChatAttachmentType::Image,
                "missing.png",
                "image/png",
            ),
            Some(dir.path().join("missing.png")),
        ),
        (
            attachment("file", ChatAttachmentType::File, "file.png", "image/png"),
            Some(file.clone()),
        ),
        (
            attachment("null", ChatAttachmentType::Image, "null.png", "image/png"),
            None,
        ),
        (
            attachment(
                "unsupported",
                ChatAttachmentType::Image,
                "vector.svg",
                "image/svg+xml",
            ),
            Some(file.clone()),
        ),
    ];
    let with = |id: &str, text: &str| {
        vec![Input {
            input_id: InputId::new(id),
            text: text.into(),
            attachments: attachments.clone(),
        }]
    };
    let fake = Fake::new().await;
    let (_, session) = open(&fake).await;
    let turn = turn_id(&session.start_turn(with("i", "hello"), settings()).await);
    tick().await;
    assert_eq!(
        steer_status(&session.steer(&turn, with("s", "more")).await),
        "accepted"
    );
    let prompts = fake.calls_of("session.prompt");
    assert_eq!(prompts.len(), 2);
    for prompt in prompts {
        let names: Vec<Value> = prompt["files"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f["name"].clone())
            .collect();
        assert_eq!(names, [json!("existing.png")]);
        let text = prompt["text"].as_str().unwrap();
        for expected in [
            "\"missing.png\" is saved at",
            "\"file.png\" is saved at",
            "\"null.png\" is unavailable",
            "\"vector.svg\" is saved at",
        ] {
            assert!(text.contains(expected), "{expected} in {text}");
        }
    }
    session.shutdown().await;
}
