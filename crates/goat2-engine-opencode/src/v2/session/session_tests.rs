//! Ported from `apps/engine-helper/test/opencode2-session.test.ts` (turns, steers, interrupts,
//! reconnect backfill, forms and permissions) against the axum fake server.

use std::sync::Arc;

use goat2_contracts::{RequestOutcome, RuntimeMode};
use goat2_engine_api::{RequestAnswer, SteerResult, TurnStartResult};
use serde_json::json;

use super::Session;
use super::fake::{Fake, input, params, selection, settings, settings_mode, tick};
use crate::seam::{Backend, Settings};
use crate::v2::test_support::RecordingSink;
use crate::v2::timing::delay;

pub(super) async fn open(fake: &Fake) -> (Arc<RecordingSink>, Session) {
    let sink = RecordingSink::new();
    let session = fake
        .start(params(), sink.clone(), delay())
        .await
        .expect("session starts");
    (sink, session)
}

pub(super) fn turn_id(result: &TurnStartResult) -> String {
    match result {
        TurnStartResult::Accepted { turn_id } => turn_id.clone(),
        other => panic!("turn not admitted: {other:?}"),
    }
}

pub(super) fn status(result: &TurnStartResult) -> &'static str {
    match result {
        TurnStartResult::Accepted { .. } => "accepted",
        TurnStartResult::Declined { .. } => "declined",
        TurnStartResult::RefusedUnowned { .. } => "refused_unowned",
        TurnStartResult::Unknown { .. } => "unknown",
    }
}

pub(super) fn steer_status(result: &SteerResult) -> &'static str {
    match result {
        SteerResult::Accepted => "accepted",
        SteerResult::Declined { .. } => "declined",
        SteerResult::RefusedUnowned { .. } => "refused_unowned",
        SteerResult::Unknown { .. } => "unknown",
    }
}

pub(super) fn answer(outcome: RequestOutcome) -> RequestAnswer {
    RequestAnswer {
        outcome,
        text: None,
        answers: None,
    }
}

pub(super) fn answered(key: &str, value: &str) -> RequestAnswer {
    let mut answers = serde_json::Map::new();
    answers.insert(key.into(), json!(value));
    RequestAnswer {
        outcome: RequestOutcome::Answered,
        text: None,
        answers: Some(answers),
    }
}

pub(super) fn me() -> &'static str {
    "session-v2"
}

#[tokio::test]
async fn creates_resumes_and_projects_a_streamed_turn_through_native_events() {
    let fake = Fake::new().await;
    let (sink, session) = open(&fake).await;
    let gate = fake.hold("prompt");
    let starting = tokio::spawn({
        let inner = session.inner.clone();
        async move { inner.start_turn(input("i", "hello"), settings()).await }
    });
    gate.reached().await;
    fake.emit("session.execution.started", json!({"sessionID": me()}));
    fake.emit(
        "session.text.delta",
        json!({"sessionID": me(), "assistantMessageID": "m", "ordinal": 0, "delta": "Hello"}),
    );
    fake.emit(
        "session.reasoning.ended",
        json!({"sessionID": me(), "assistantMessageID": "m", "ordinal": 0, "text": "Think"}),
    );
    fake.emit(
        "session.text.ended",
        json!({"sessionID": me(), "assistantMessageID": "m", "ordinal": 0, "text": "Hello world"}),
    );
    fake.emit("session.execution.succeeded", json!({"sessionID": me()}));
    tick().await;
    assert!(sink.events().is_empty(), "{:?}", sink.events());
    gate.release();
    assert_eq!(status(&starting.await.unwrap()), "accepted");
    assert!(
        sink.wait_until(|s| s.finished() == ["done"]).await,
        "{:?}",
        sink.events()
    );
    assert_eq!(sink.text(), "Hello world");
    assert_eq!(sink.of("content_delta")[0]["streamKind"], "reasoning_text");
    assert_eq!(fake.count("session.create"), 1);
    session.shutdown().await;
    let resumed = Fake::new().await;
    let next = resumed
        .start(
            crate::seam::StartParams {
                resume: Some("session-v2".into()),
                ..params()
            },
            RecordingSink::new(),
            delay(),
        )
        .await
        .unwrap();
    assert_eq!(resumed.count("session.get"), 1);
    next.shutdown().await;
}

#[tokio::test]
async fn steers_settle_before_terminal_including_terminal_followed_by_delivery() {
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
    let steer = fake.calls_of("session.prompt").last().cloned().unwrap();
    fake.emit("session.execution.succeeded", json!({"sessionID": me()}));
    fake.emit(
        "session.inbox.delivered",
        json!({"sessionID": me(), "inboxID": steer["id"]}),
    );
    tick().await;
    assert!(sink.finished().is_empty());
    fake.emit("session.execution.started", json!({"sessionID": me()}));
    fake.emit("session.execution.succeeded", json!({"sessionID": me()}));
    assert!(sink.wait_until(|s| !s.finished().is_empty()).await);
    let settled = sink
        .position(|e| e["type"] == "steer_updated" && e["status"]["type"] == "completed")
        .unwrap();
    let ended = sink.position(|e| e["type"] == "turn_finished").unwrap();
    assert!(ended > settled);
    session.shutdown().await;
}

#[tokio::test]
async fn a_bare_compact_turn_uses_the_native_compaction_request() {
    let fake = Fake::new().await;
    let (sink, session) = open(&fake).await;
    assert_eq!(
        status(&session.start_turn(input("i", "/compact"), settings()).await),
        "accepted"
    );
    tick().await;
    assert_eq!(fake.count("session.prompt"), 0);
    let compact = fake.calls_of("session.compact")[0].clone();
    assert_eq!(compact["sessionID"], me());
    assert!(
        compact["id"]
            .as_str()
            .unwrap()
            .starts_with("msg_goat2_turn_")
    );
    fake.emit("session.compaction.started", json!({"sessionID": me()}));
    fake.emit(
        "session.compaction.ended",
        json!({"sessionID": me(), "text": "Summary"}),
    );
    fake.emit("session.execution.succeeded", json!({"sessionID": me()}));
    assert!(
        sink.wait_until(|s| s
            .count(|e| e["type"] == "item_completed" && e["item"]["type"] == "compaction")
            == 1)
            .await
    );
    session.shutdown().await;
}

#[tokio::test]
async fn resuming_follows_the_requested_working_directory() {
    let fake = Fake::new().await;
    fake.with(|st| st.native_directory = Some("/old".into()));
    let session = fake
        .start(
            crate::seam::StartParams {
                resume: Some("session-v2".into()),
                ..params()
            },
            RecordingSink::new(),
            delay(),
        )
        .await
        .unwrap();
    assert_eq!(
        fake.calls_of("session.move"),
        [json!({"sessionID": "session-v2", "directory": "/tmp"})]
    );
    session.shutdown().await;
}

#[tokio::test]
async fn permissions_and_forms_roundtrip_on_their_asking_session() {
    let fake = Fake::new().await;
    let (sink, session) = open(&fake).await;
    assert_eq!(
        status(&session.start_turn(input("i", "hold"), settings()).await),
        "accepted"
    );
    tick().await;
    fake.emit(
        "permission.asked",
        json!({"id": "p", "sessionID": me(), "action": "shell", "resources": ["*"], "save": ["*"]}),
    );
    fake.emit("form.created", json!({"form": {"id": "q", "sessionID": me(), "title": "Q", "fields": [{"key": "answer", "type": "string"}]}}));
    assert!(sink.wait_until(|s| s.of("request_opened").len() == 2).await);
    session
        .answer_request("p", answer(RequestOutcome::AcceptForSession))
        .await
        .unwrap();
    session
        .answer_request("q", answered("answer", "yes"))
        .await
        .unwrap();
    assert_eq!(
        fake.calls_of("session.form.reply")[0]["answer"],
        json!({"answer": "yes"})
    );
    assert_eq!(sink.of("request_closed").len(), 2);
    session.shutdown().await;
}

#[tokio::test]
async fn applies_runtime_mode_and_model_only_variant_changes() {
    let fake = Fake::new().await;
    let (_, session) = open(&fake).await;
    let changed = Settings {
        runtime_mode: RuntimeMode::ApprovalRequired,
        model_selection: selection(Some(json!([{"id": "variant", "value": "high"}]))),
        ..settings()
    };
    session.set_config(changed).await.unwrap();
    assert_eq!(fake.count("session.update"), 1);
    assert_eq!(
        fake.calls_of("session.switchModel")[0]["model"]["variant"],
        "high"
    );
    session.shutdown().await;
}

#[tokio::test]
async fn create_set_config_and_the_next_turn_each_send_the_chosen_native_variant() {
    let fake = Fake::new().await;
    fake.with(|st| st.models = vec![json!({"providerID": "test", "id": "model", "variants": [{"id": "high"}, {"id": "low"}], "limit": {"context": 1000}})]);
    let choose = |variant: &str| Settings {
        model_selection: selection(Some(json!([{"id": "variant", "value": variant}]))),
        ..settings()
    };
    let session = fake
        .start(
            crate::seam::StartParams {
                settings: choose("high"),
                ..params()
            },
            RecordingSink::new(),
            delay(),
        )
        .await
        .unwrap();
    assert_eq!(
        fake.calls_of("session.create")[0]["model"]["variant"],
        "high"
    );
    session.set_config(choose("low")).await.unwrap();
    assert_eq!(
        fake.calls_of("session.switchModel").last().unwrap()["model"]["variant"],
        "low"
    );
    assert_eq!(
        status(
            &session
                .start_turn(input("i", "hello"), choose("high"))
                .await
        ),
        "accepted"
    );
    assert_eq!(
        fake.calls_of("session.switchModel").last().unwrap()["model"]["variant"],
        "high"
    );
    session.shutdown().await;
}

#[tokio::test]
async fn interrupts_do_not_claim_success_before_native_confirmation() {
    let fake = Fake::new().await;
    let (sink, session) = open(&fake).await;
    let turn = turn_id(&session.start_turn(input("i", "hold"), settings()).await);
    tick().await;
    let gate = fake.hold_interrupt(None);
    let interrupting = tokio::spawn({
        let inner = session.inner.clone();
        let turn = turn.clone();
        async move { inner.interrupt(&turn).await }
    });
    gate.reached().await;
    fake.emit("session.execution.succeeded", json!({"sessionID": me()}));
    tick().await;
    assert!(sink.finished().is_empty());
    gate.release();
    interrupting.await.unwrap().unwrap();
    assert!(
        sink.wait_until(|s| s.finished() == ["interrupted"]).await,
        "{:?}",
        sink.finished()
    );
    session.shutdown().await;
}

#[tokio::test]
async fn shutdown_returns_unknown_during_native_prompt_admission_without_a_late_acceptance() {
    let fake = Fake::new().await;
    let (sink, session) = open(&fake).await;
    let gate = fake.hold("prompt");
    let starting = tokio::spawn({
        let inner = session.inner.clone();
        async move { inner.start_turn(input("i", "hold"), settings()).await }
    });
    gate.reached().await;
    session.shutdown().await;
    assert_eq!(status(&starting.await.unwrap()), "unknown");
    let count = sink.events().len();
    gate.release();
    tick().await;
    assert_eq!(sink.events().len(), count);
    assert!(sink.finished().is_empty());
}

#[tokio::test]
async fn native_configuration_failures_do_not_expose_provider_error_text() {
    let fake = Fake::new().await;
    let (_, session) = open(&fake).await;
    fake.with(|st| st.update_failure = true);
    let error = session
        .set_config(settings_mode(RuntimeMode::ApprovalRequired))
        .await
        .unwrap_err();
    let shown = error.to_string();
    assert!(
        shown.ends_with("OpenCode 2 configuration update failed"),
        "{shown}"
    );
    assert!(!shown.contains("synthetic-secret-token"));
    session.shutdown().await;
}

#[tokio::test]
async fn declares_that_unread_steers_are_taken_back_if_the_session_dies() {
    let fake = Fake::new().await;
    let (_, session) = open(&fake).await;
    assert!(session.unread_steers_cancelled_on_exit());
    session.shutdown().await;
}

#[tokio::test]
async fn question_tool_completion_does_not_break_session() {
    let fake = Fake::new().await;
    let (sink, session) = open(&fake).await;
    assert_eq!(
        status(
            &session
                .start_turn(input("in-1", "ask me"), settings())
                .await
        ),
        "accepted"
    );
    fake.emit("session.execution.started", json!({"sessionID": me()}));
    fake.emit(
        "session.tool.input.started",
        json!({"sessionID": me(), "assistantMessageID": "m1", "ordinal": 0, "id": "tool-q1", "name": "question"}),
    );
    fake.emit(
        "session.tool.called",
        json!({"sessionID": me(), "assistantMessageID": "m1", "ordinal": 0, "id": "tool-q1", "name": "question", "input": {"question": "Proceed?"}}),
    );
    fake.emit(
        "session.tool.success",
        json!({"sessionID": me(), "assistantMessageID": "m1", "ordinal": 0, "id": "tool-q1", "name": "question", "output": "yes"}),
    );
    fake.emit("session.execution.succeeded", json!({"sessionID": me()}));
    assert!(
        sink.wait_until(|s| s.finished() == ["done"]).await,
        "{:?}",
        sink.events()
    );
    assert!(
        sink.of("tool_started").is_empty(),
        "question tool should not emit a normal tool_started event: {:?}",
        sink.events()
    );
    assert!(
        sink.of("session_status").is_empty(),
        "session must not break on question tool completion: {:?}",
        sink.events()
    );
    session.shutdown().await;
}

#[tokio::test]
async fn open_parallelizes_independent_resume_and_create_setup_calls() {
    use crate::v2::timing::delay as session_timing;

    // 1. Fresh session without explicit variant overlaps model.list + session.create.
    let fake_create = Fake::new().await;
    let gate_models = fake_create.hold("model_list");
    let gate_create = fake_create.hold("session_create");
    let opening = tokio::spawn({
        let fake = fake_create.clone();
        async move {
            fake.start(params(), RecordingSink::new(), session_timing())
                .await
        }
    });
    tokio::time::timeout(std::time::Duration::from_secs(2), async {
        gate_models.reached().await;
        gate_create.reached().await;
    })
    .await
    .expect(
        "model.list and session.create must run concurrently when no explicit variant is selected",
    );
    gate_models.release();
    gate_create.release();
    let created = opening.await.unwrap().expect("create succeeds");
    created.shutdown().await;

    // 2. Resume overlaps the first batch (model.list, session.get, session.active) and the
    //    second batch (permission.list, form.list, inbox.list).
    let fake_resume = Fake::new().await;
    let g_models = fake_resume.hold("model_list");
    let g_get = fake_resume.hold("session_get");
    let g_active = fake_resume.hold("active");
    let g_perm = fake_resume.hold("permission_list");
    let g_form = fake_resume.hold("form_list");
    let g_inbox = fake_resume.hold("inbox_list");
    let resuming = tokio::spawn({
        let fake = fake_resume.clone();
        async move {
            fake.start(
                crate::seam::StartParams {
                    resume: Some("session-v2".into()),
                    ..params()
                },
                RecordingSink::new(),
                session_timing(),
            )
            .await
        }
    });
    tokio::time::timeout(std::time::Duration::from_secs(2), async {
        g_models.reached().await;
        g_get.reached().await;
        g_active.reached().await;
    })
    .await
    .expect("resume first batch (model.list, session.get, session.active) must run concurrently");
    g_models.release();
    g_get.release();
    g_active.release();

    tokio::time::timeout(std::time::Duration::from_secs(2), async {
        g_perm.reached().await;
        g_form.reached().await;
        g_inbox.reached().await;
    })
    .await
    .expect("resume second batch (permission.list, form.list, inbox.list) must run concurrently");
    g_perm.release();
    g_form.release();
    g_inbox.release();

    let resumed = resuming.await.unwrap().expect("resume succeeds");
    resumed.shutdown().await;
}
