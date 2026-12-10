//! The rest of `apps/engine-helper/test/opencode2-session.test.ts`.

use std::time::Duration;

use goat2_contracts::{ChatAttachment, ChatAttachmentType, InputId, RequestOutcome, RuntimeMode};
use goat2_engine_api::{EngineInputKind, Instructions};
use serde_json::{Value, json};
use tokio::sync::mpsc;

use super::fake::{Fake, held, input, instant, params, settings, settings_mode, tick, with_mcp};
use super::session_tests::{answer, answered, me, open, status, steer_status, turn_id};
use crate::seam::{Backend, ExternalServer, Input, StartParams};
use crate::v2::test_support::RecordingSink;
use crate::v2::timing::{Signal, delay};

fn spawn_turn(
    session: &super::Session,
    inputs: Vec<Input>,
    settings: crate::seam::Settings,
) -> tokio::task::JoinHandle<goat2_engine_api::TurnStartResult> {
    let inner = session.inner.clone();
    tokio::spawn(async move { inner.start_turn(inputs, settings).await })
}

fn spawn_steer(
    session: &super::Session,
    turn: &str,
    inputs: Vec<Input>,
) -> tokio::task::JoinHandle<goat2_engine_api::SteerResult> {
    let inner = session.inner.clone();
    let turn = turn.to_owned();
    tokio::spawn(async move { inner.steer(&turn, inputs).await })
}

#[tokio::test]
async fn the_selected_runtime_drives_real_sse_decoding_and_a_complete_turn() {
    let fake = Fake::new().await;
    let sink = RecordingSink::new();
    let start = StartParams {
        external: Some(ExternalServer {
            url: fake.url.clone(),
            password: "synthetic-runtime-password".into(),
        }),
        ..params()
    };
    let session = crate::v2::start(start, sink.clone()).await.expect("starts");
    // The owned or external server's credentials are registered for redaction (the TS safeHost).
    assert!(
        sink.secrets()
            .contains(&"synthetic-runtime-password".to_owned()),
        "{:?}",
        sink.secrets().len()
    );
    assert_eq!(
        status(&session.start_turn(input("i", "hello"), settings()).await),
        "accepted"
    );
    tick().await;
    fake.emit("session.execution.started", json!({"sessionID": me()}));
    fake.emit(
        "session.tool.input.started",
        json!({"sessionID": me(), "assistantMessageID": "m", "id": "sh", "name": "bash"}),
    );
    fake.emit("session.tool.called", json!({"sessionID": me(), "assistantMessageID": "m", "id": "sh", "input": {"command": "ls"}, "executed": true}));
    fake.emit("session.tool.success", json!({"sessionID": me(), "assistantMessageID": "m", "id": "sh", "executed": true, "content": [{"type": "text", "text": "ok"}], "metadata": {"exit": 0}}));
    fake.emit(
        "session.reasoning.ended",
        json!({"sessionID": me(), "assistantMessageID": "m", "ordinal": 0, "text": "Think"}),
    );
    fake.emit("session.step.ended", json!({"sessionID": me(), "tokens": {"input": 7, "output": 8, "reasoning": 2, "cache": {"read": 3, "write": 4}}}));
    fake.emit("session.execution.succeeded", json!({"sessionID": me()}));
    assert!(
        sink.wait_until(|s| s.finished() == ["done"]).await,
        "{:?}",
        sink.events()
    );
    assert_eq!(
        sink.count(|e| e["type"] == "item_completed" && e["item"]["type"] == "command_execution"),
        1
    );
    assert!(
        sink.count(|e| e["type"] == "content_delta" && e["streamKind"] == "reasoning_text") > 0
    );
    assert_eq!(sink.of("token_usage")[0]["usage"]["usedTokens"], 22);
    assert!(session.live_capabilities().is_some());
    session.shutdown().await;
}

#[tokio::test]
async fn a_malformed_execution_terminal_fails_visibly() {
    let fake = Fake::new().await;
    let (sink, session) = open(&fake).await;
    assert_eq!(
        status(
            &session
                .start_turn(input("i", "bad-terminal"), settings())
                .await
        ),
        "accepted"
    );
    tick().await;
    fake.emit("session.execution.succeeded", json!({}));
    assert!(sink.wait_until(|s| !s.failures().is_empty()).await);
    assert_eq!(
        sink.failures(),
        ["OpenCode 2 execution event could not be routed"]
    );
    assert_eq!(sink.finished(), ["failed"]);
    session.shutdown().await;
}

#[tokio::test]
async fn overlapping_steers_cannot_release_an_old_terminal_after_one_delivery_and_one_cancellation()
{
    let fake = Fake::new().await;
    let (sink, session) = open(&fake).await;
    let turn = turn_id(&session.start_turn(input("i", "hold"), settings()).await);
    tick().await;
    fake.emit("session.execution.started", json!({"sessionID": me()}));
    tick().await;
    assert_eq!(
        steer_status(&session.steer(&turn, input("a", "one")).await),
        "accepted"
    );
    assert_eq!(
        steer_status(&session.steer(&turn, input("b", "two")).await),
        "accepted"
    );
    tick().await;
    let prompts = fake.calls_of("session.prompt");
    let (a, b) = (
        prompts[prompts.len() - 2]["id"].clone(),
        prompts[prompts.len() - 1]["id"].clone(),
    );
    fake.emit("session.execution.succeeded", json!({"sessionID": me()}));
    fake.emit(
        "session.inbox.delivered",
        json!({"sessionID": me(), "inboxID": a}),
    );
    fake.emit(
        "session.inbox.cancelled",
        json!({"sessionID": me(), "inboxID": b}),
    );
    fake.emit(
        "session.inbox.delivered",
        json!({"sessionID": me(), "inboxID": a}),
    );
    tick().await;
    assert!(sink.finished().is_empty());
    fake.emit("session.execution.started", json!({"sessionID": me()}));
    fake.emit(
        "session.text.ended",
        json!({"sessionID": me(), "assistantMessageID": "next", "ordinal": 0, "text": "next"}),
    );
    fake.emit("session.execution.succeeded", json!({"sessionID": me()}));
    assert!(sink.wait_until(|s| !s.finished().is_empty()).await);
    let updates: Vec<(Value, Value)> = sink
        .of("steer_updated")
        .iter()
        .map(|e| (e["inputIds"].clone(), e["status"]["type"].clone()))
        .collect();
    assert_eq!(
        updates,
        [
            (json!(["a"]), json!("completed")),
            (json!(["b"]), json!("cancelled"))
        ]
    );
    let end = sink.position(|e| e["type"] == "turn_finished").unwrap();
    let last = sink
        .events()
        .iter()
        .rposition(|e| e["type"] == "steer_updated")
        .unwrap();
    assert!(end > last);
    session.shutdown().await;
}

#[tokio::test]
async fn an_uncertain_steer_reply_after_native_failure_is_never_accepted_or_settled() {
    let fake = Fake::new().await;
    let (sink, session) = open(&fake).await;
    let turn = turn_id(&session.start_turn(input("i", "hold"), settings()).await);
    tick().await;
    let gate = fake.hold("prompt");
    let steering = spawn_steer(&session, &turn, input("s", "hold"));
    gate.reached().await;
    fake.emit(
        "session.execution.failed",
        json!({"sessionID": me(), "error": {"type": "unknown", "message": "synthetic"}}),
    );
    assert!(sink.wait_until(|s| s.finished() == ["failed"]).await);
    gate.release();
    assert_eq!(steer_status(&steering.await.unwrap()), "unknown");
    tick().await;
    assert!(sink.of("steer_updated").is_empty());
    assert_eq!(sink.finished().len(), 1);
    session.shutdown().await;
}

#[tokio::test]
async fn passes_the_goat_token_and_waits_for_first_mcp_tools_on_older_servers() {
    let fake = Fake::new().await;
    let sink = RecordingSink::new();
    let gate = Signal::new();
    let (reached, mut waits) = mpsc::unbounded_channel();
    let session = fake
        .start(with_mcp(params()), sink, held(gate.clone(), reached))
        .await
        .unwrap();
    let starting = spawn_turn(&session, input("i", "hello"), settings());
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(10), waits.recv())
            .await
            .unwrap(),
        Some(Duration::from_millis(250))
    );
    let add = fake.calls_of("mcp.add")[0].clone();
    assert_eq!(add["server"], "goat-thread-v2");
    assert_eq!(
        add["config"]["headers"]["Authorization"],
        "Bearer synthetic-token"
    );
    assert_eq!(fake.count("session.prompt"), 0);
    gate.abort();
    assert_eq!(status(&starting.await.unwrap()), "accepted");
    session.shutdown().await;
    assert_eq!(fake.count("mcp.remove"), 1);
}

#[tokio::test]
async fn newer_servers_do_not_wait_for_mcp_tools() {
    let fake = Fake::with_version("2.2.6").await;
    let (reached, mut waits) = mpsc::unbounded_channel();
    let session = fake
        .start(
            with_mcp(params()),
            RecordingSink::new(),
            held(Signal::new(), reached),
        )
        .await
        .unwrap();
    assert_eq!(
        status(&session.start_turn(input("i", "hello"), settings()).await),
        "accepted"
    );
    assert!(waits.try_recv().is_err());
    session.shutdown().await;
}

#[tokio::test]
async fn shutdown_during_mcp_readiness_cannot_release_a_later_prompt() {
    let fake = Fake::new().await;
    let (reached, mut waits) = mpsc::unbounded_channel();
    let session = fake
        .start(
            with_mcp(params()),
            RecordingSink::new(),
            held(Signal::new(), reached),
        )
        .await
        .unwrap();
    let starting = spawn_turn(&session, input("i", "hello"), settings());
    tokio::time::timeout(Duration::from_secs(10), waits.recv())
        .await
        .unwrap();
    session.shutdown().await;
    assert_eq!(status(&starting.await.unwrap()), "declined");
    assert_eq!(fake.count("session.prompt"), 0);
}

#[tokio::test]
async fn reconnects_backfills_the_owned_prompt_and_settles_from_native_history() {
    let fake = Fake::new().await;
    let sink = RecordingSink::new();
    let session = fake.start(params(), sink.clone(), instant()).await.unwrap();
    assert_eq!(
        status(&session.start_turn(input("i", "hold"), settings()).await),
        "accepted"
    );
    tick().await;
    let prompt = fake.calls_of("session.prompt")[0]["id"].clone();
    fake.emit("session.execution.started", json!({"sessionID": me()}));
    fake.emit(
        "session.text.delta",
        json!({"sessionID": me(), "assistantMessageID": "m", "ordinal": 0, "delta": "Hello"}),
    );
    tick().await;
    fake.with(|st| {
        st.history = vec![
            json!({"id": "idle", "type": "idle", "outcome": "succeeded", "time": {"created": 3}}),
            json!({"id": "m", "type": "assistant", "time": {"created": 2, "streamed": 3}, "content": [{"type": "text", "text": "Hello world"}]}),
            json!({"id": prompt, "type": "user", "text": "hold", "time": {"created": 1}}),
        ];
        st.reconnect_failures = 1;
    });
    fake.break_stream();
    assert!(
        sink.wait_until(|s| !s.finished().is_empty()).await,
        "{:?}",
        sink.failures()
    );
    assert_eq!(fake.count("reconnect"), 2);
    assert!(fake.count("message.list") > 0);
    assert_eq!(sink.text(), "Hello world");
    assert_eq!(
        sink.count(|e| e["type"] == "item_completed" && e["item"]["type"] == "assistant_message"),
        1
    );
    assert_eq!(sink.finished(), ["done"]);
    assert!(sink.failures().is_empty());
    session.shutdown().await;
}

#[tokio::test]
async fn fails_visibly_when_reconnect_cannot_establish_the_owned_prompt() {
    let fake = Fake::new().await;
    let sink = RecordingSink::new();
    let session = fake.start(params(), sink.clone(), instant()).await.unwrap();
    assert_eq!(
        status(&session.start_turn(input("i", "hold"), settings()).await),
        "accepted"
    );
    tick().await;
    fake.break_stream();
    assert!(sink.wait_until(|s| !s.failures().is_empty()).await);
    assert_eq!(
        sink.failures(),
        ["OpenCode 2 could not reconcile the event stream"]
    );
    assert_eq!(sink.finished(), ["failed"]);
    session.shutdown().await;
}

#[tokio::test]
async fn a_stream_that_cannot_reconnect_fails_the_session() {
    let fake = Fake::new().await;
    let sink = RecordingSink::new();
    let session = fake.start(params(), sink.clone(), instant()).await.unwrap();
    fake.with(|st| st.reconnect_failures = 5);
    fake.break_stream();
    assert!(sink.wait_until(|s| !s.failures().is_empty()).await);
    assert_eq!(
        sink.failures(),
        ["OpenCode 2 event stream could not reconnect"]
    );
    assert_eq!(fake.count("reconnect"), 5);
    session.shutdown().await;
}

#[tokio::test]
async fn an_event_that_is_not_json_is_a_lost_stream_that_reconnects() {
    let fake = Fake::new().await;
    let sink = RecordingSink::new();
    let session = fake.start(params(), sink.clone(), instant()).await.unwrap();
    fake.emit_raw("not json");
    assert!(fake_wait(&fake, "reconnect", 1).await);
    assert!(sink.failures().is_empty(), "{:?}", sink.failures());
    assert_eq!(
        status(&session.start_turn(input("i", "hold"), settings()).await),
        "accepted"
    );
    session.shutdown().await;
}

async fn fake_wait(fake: &Fake, method: &str, count: usize) -> bool {
    for _ in 0..400 {
        if fake.count(method) >= count {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    false
}

#[tokio::test]
async fn process_exit_fails_only_its_own_session() {
    let (one, two) = (Fake::new().await, Fake::new().await);
    let (first, a) = open(&one).await;
    let (second, b) = open(&two).await;
    one.crash();
    assert!(first.wait_until(|s| !s.failures().is_empty()).await);
    assert_eq!(first.failures(), ["OpenCode 2 server exited"]);
    assert!(second.failures().is_empty());
    assert_eq!(
        status(&b.start_turn(input("i", "hold"), settings()).await),
        "accepted"
    );
    assert!(one.count("close") >= 1);
    a.shutdown().await;
    b.shutdown().await;
}

#[tokio::test]
async fn a_failed_turn_releases_an_unresolved_steer_as_unknown_before_its_http_reply() {
    let fake = Fake::new().await;
    let (sink, session) = open(&fake).await;
    let turn = turn_id(&session.start_turn(input("i", "hold"), settings()).await);
    tick().await;
    let gate = fake.hold("prompt");
    let steering = spawn_steer(&session, &turn, input("s", "hold"));
    gate.reached().await;
    fake.emit(
        "session.execution.failed",
        json!({"sessionID": me(), "error": {"type": "unknown", "message": "synthetic"}}),
    );
    assert_eq!(steer_status(&steering.await.unwrap()), "unknown");
    let count = sink.events().len();
    gate.release();
    tick().await;
    assert_eq!(sink.events().len(), count);
    assert!(sink.of("steer_updated").is_empty());
    session.shutdown().await;
}

#[tokio::test]
async fn unsettled_accepted_steering_is_cancelled_before_a_bounded_recovery_failure() {
    let fake = Fake::new().await;
    let sink = RecordingSink::new();
    let gate = Signal::new();
    let (reached, mut waits) = mpsc::unbounded_channel();
    let session = fake
        .start(params(), sink.clone(), held(gate.clone(), reached))
        .await
        .unwrap();
    let turn = turn_id(&session.start_turn(input("i", "hold"), settings()).await);
    tick().await;
    fake.emit("session.execution.started", json!({"sessionID": me()}));
    tick().await;
    assert_eq!(
        steer_status(&session.steer(&turn, input("s", "hold")).await),
        "accepted"
    );
    tick().await;
    fake.emit("session.execution.succeeded", json!({"sessionID": me()}));
    tokio::time::timeout(Duration::from_secs(10), waits.recv())
        .await
        .unwrap();
    assert!(sink.finished().is_empty());
    gate.abort();
    assert!(sink.wait_until(|s| !s.finished().is_empty()).await);
    let settled = sink
        .position(|e| e["type"] == "steer_updated" && e["status"]["type"] == "cancelled")
        .unwrap();
    let terminal = sink
        .position(|e| e["type"] == "turn_finished" && e["outcome"]["type"] == "failed")
        .unwrap();
    assert!(terminal > settled);
    assert_eq!(
        sink.failures(),
        ["OpenCode 2 could not settle queued steering"]
    );
    session.shutdown().await;
}

#[tokio::test]
async fn external_native_input_is_recorded_and_replayed_in_its_continuation() {
    let fake = Fake::new().await;
    let (sink, session) = open(&fake).await;
    fake.emit("session.inbox.enqueued", json!({"sessionID": me(), "inboxID": "foreign", "item": {"type": "user", "payload": {"text": "external"}, "delivery": "queue"}}));
    fake.emit("session.execution.started", json!({"sessionID": me()}));
    fake.emit(
        "session.inbox.delivered",
        json!({"sessionID": me(), "inboxID": "foreign"}),
    );
    fake.emit("session.execution.succeeded", json!({"sessionID": me()}));
    assert!(
        sink.wait_until(|s| !s.of("continuation_requested").is_empty())
            .await
    );
    let offer = sink.of("continuation_requested")[0].clone();
    let key = offer["key"].as_str().unwrap();
    let text = offer["text"].as_str().unwrap();
    assert_eq!(
        status(
            &session
                .start_continuation(key, input("wake", text), settings())
                .await
        ),
        "accepted"
    );
    assert!(
        sink.wait_until(|s| s.count(|e| e["type"] == "item_completed"
            && e["item"]["type"] == "user_message"
            && e["item"]["text"] == "external")
            == 1)
            .await
    );
    assert_eq!(
        status(
            &session
                .start_continuation(key, input("wake", text), settings())
                .await
        ),
        "declined"
    );
    assert!(sink.failures().is_empty());
    session.shutdown().await;
}

#[tokio::test]
async fn a_late_own_prompt_is_not_replayed_as_an_external_user_message() {
    let fake = Fake::new().await;
    let (sink, session) = open(&fake).await;
    let id = format!("msg_t3_turn_{}:old", me());
    fake.emit("session.inbox.enqueued", json!({"sessionID": me(), "inboxID": id, "item": {"type": "user", "payload": {"text": "old"}, "delivery": "queue"}}));
    fake.emit("session.execution.started", json!({"sessionID": me()}));
    fake.emit(
        "session.inbox.delivered",
        json!({"sessionID": me(), "inboxID": id}),
    );
    fake.emit("session.execution.succeeded", json!({"sessionID": me()}));
    assert!(
        sink.wait_until(|s| !s.of("continuation_requested").is_empty())
            .await
    );
    let offer = sink.of("continuation_requested")[0].clone();
    assert_eq!(
        status(
            &session
                .start_continuation(
                    offer["key"].as_str().unwrap(),
                    input("wake", offer["text"].as_str().unwrap()),
                    settings()
                )
                .await
        ),
        "accepted"
    );
    assert!(sink.wait_until(|s| !s.finished().is_empty()).await);
    assert_eq!(
        sink.count(|e| e["type"] == "item_completed" && e["item"]["type"] == "user_message"),
        0
    );
    session.shutdown().await;
}

#[tokio::test]
async fn an_unsupported_form_fails_once_and_cannot_terminate_a_later_turn() {
    let fake = Fake::new().await;
    let (sink, session) = open(&fake).await;
    assert_eq!(
        status(&session.start_turn(input("i", "hold"), settings()).await),
        "accepted"
    );
    tick().await;
    fake.emit("form.created", json!({"form": {"id": "unsupported", "sessionID": me(), "title": "Q", "fields": [{"key": "url", "type": "external", "url": "https://example.invalid"}]}}));
    assert!(sink.wait_until(|s| s.finished() == ["failed"]).await);
    assert_eq!(fake.count("session.form.cancel"), 1);
    assert_eq!(
        sink.of("turn_finished")[0]["outcome"]["reason"],
        "OpenCode asked for a link to open, which cannot be shown"
    );
    assert_eq!(
        status(&session.start_turn(input("next", "hold"), settings()).await),
        "declined"
    );
    fake.emit(
        "session.execution.interrupted",
        json!({"sessionID": me(), "reason": "user"}),
    );
    tick().await;
    assert_eq!(
        status(&session.start_turn(input("next", "hold"), settings()).await),
        "accepted"
    );
    session.shutdown().await;
}

#[tokio::test]
async fn pre_submission_failures_decline_and_never_claim_uncertain_prompt_delivery() {
    for mode in ["active", "mcp"] {
        let fake = Fake::new().await;
        let sink = RecordingSink::new();
        let session = fake
            .start(with_mcp(params()), sink.clone(), delay())
            .await
            .unwrap();
        fake.with(|st| {
            if mode == "active" {
                st.active_failure = true
            } else {
                st.mcp_failure = true
            }
        });
        assert_eq!(
            status(&session.start_turn(input("i", "hello"), settings()).await),
            "declined",
            "{mode}"
        );
        assert_eq!(fake.count("session.prompt"), 0);
        assert!(sink.finished().is_empty());
        session.shutdown().await;
    }
}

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
    assert_eq!(cancels, [json!("msg_t3_steer_left")]);
    session.shutdown().await;
    let failing = Fake::new().await;
    failing.with(|st| {
        st.inbox.insert(
            "session-v2".into(),
            vec![json!({"id": "msg_t3_steer_left"})],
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
            kind: EngineInputKind::Prompt,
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
