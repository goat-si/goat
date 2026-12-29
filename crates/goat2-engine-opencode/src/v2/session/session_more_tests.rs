//! The rest of `apps/engine-helper/test/opencode2-session.test.ts`.

use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::mpsc;

use super::fake::{Fake, held, input, instant, params, settings, tick, with_mcp};
use super::session_tests::{me, open, status, steer_status, turn_id};
use crate::seam::{Backend, ExternalServer, Input, StartParams};
use crate::v2::test_support::RecordingSink;
use crate::v2::timing::{Signal, delay};

pub(super) fn spawn_turn(
    session: &super::Session,
    inputs: Vec<Input>,
    settings: crate::seam::Settings,
) -> tokio::task::JoinHandle<goat2_engine_api::TurnStartResult> {
    let inner = session.inner.clone();
    tokio::spawn(async move { inner.start_turn(inputs, settings).await })
}

pub(super) fn spawn_steer(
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
    let active_before = fake.count("session.active");
    fake.emit_raw("not json");
    assert!(fake_wait(&fake, "reconnect", 1).await);
    // `fake` records `reconnect` as soon as GET /event arrives, before `recover()` finishes
    // reconciling (`session.active`) and clears `st.recovering`; wait for recovery to settle so
    // `start_turn` does not race against `st.recovering == true` and decline.
    assert!(fake_wait(&fake, "session.active", active_before + 1).await);
    assert!(wait_recovered(&session).await);
    assert!(sink.failures().is_empty(), "{:?}", sink.failures());
    assert_eq!(
        status(&session.start_turn(input("i", "hold"), settings()).await),
        "accepted"
    );
    session.shutdown().await;
}

async fn wait_recovered(session: &super::Session) -> bool {
    for _ in 0..400 {
        if !session.inner.st().recovering {
            return true;
        }
        // discipline-allow: test-fixed-sleep bounded poll (10 s) until consume::recover clears st.recovering
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    false
}

pub(super) async fn fake_wait(fake: &Fake, method: &str, count: usize) -> bool {
    for _ in 0..400 {
        if fake.count(method) >= count {
            return true;
        }
        // discipline-allow: test-fixed-sleep bounded poll (10 s) for the fake server's request count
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
    late_own_prompt_is_not_replayed("msg_goat2_turn_").await;
}

#[tokio::test]
async fn a_late_own_prompt_of_an_earlier_build_is_not_replayed() {
    late_own_prompt_is_not_replayed("msg_t3_turn_").await;
}

async fn late_own_prompt_is_not_replayed(prefix: &str) {
    let fake = Fake::new().await;
    let (sink, session) = open(&fake).await;
    let id = format!("{prefix}{}:old", me());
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
async fn usage_limit_retry_carries_reset_at_to_terminal_v2_execution_failure() {
    let fake = Fake::new().await;
    let (sink, session) = open(&fake).await;
    assert_eq!(
        status(&session.start_turn(input("i", "hold"), settings()).await),
        "accepted"
    );
    tick().await;
    fake.emit("session.execution.started", json!({"sessionID": me()}));
    fake.emit(
        "session.step.failed",
        json!({
            "sessionID": me(),
            "error": {
                "type": "account_rate_limit",
                "message": "Limit reached, resets at 2026-12-21T19:45:00+02:00 SECRET123"
            }
        }),
    );
    fake.emit(
        "session.execution.failed",
        json!({
            "sessionID": me(),
            "error": {
                "type": "free_tier_limit",
                "message": "Usage limit reached without timestamp SECRET123"
            }
        }),
    );
    assert!(sink.wait_until(|s| s.finished() == ["failed"]).await);
    let limited = sink.of("usage_limited");
    assert_eq!(limited.len(), 1, "{limited:?}");
    assert_eq!(limited[0]["resetAt"], "2026-12-21T17:45:00.000Z");
    let errors: Vec<Value> = sink
        .of("item_completed")
        .into_iter()
        .filter(|e| e["item"]["type"] == "error")
        .collect();
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert_eq!(errors[0]["item"]["failure"]["class"], "usage_limit");
    assert_eq!(
        errors[0]["item"]["failure"]["resetAt"],
        "2026-12-21T17:45:00.000Z"
    );
    assert!(!format!("{:?}", sink.events()).contains("SECRET123"));
    session.shutdown().await;
}
