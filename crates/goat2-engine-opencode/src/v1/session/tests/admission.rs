//! Prompt admission: definite and uncertain submissions, `/compact›, shutdown during admission,
//! and steers that fail (`opencode-admission.test.ts›).
//!
//! Not ported: `busy supersedes an uncertain steer's deferred idle callback›. It relies on a bus
//! event routed in JavaScript microtasks always running before a `setImmediate› callback; a Rust
//! test cannot place an SSE event between the steer's reply and its spawned re-check. The re-check
//! itself (`turn.admission.idle› read again when the callback runs) is covered by
//! [native_activity_after_an_early_idle_supersedes_it_before_an_uncertain_steer_reply].

use serde_json::json;

use super::*;

#[tokio::test]
async fn a_failed_prompt_submission_is_not_reported_accepted() {
    let h = start().await;
    assert_eq!(
        h.start_turn("fail-prompt").await,
        TurnStartResult::Unknown {
            reason: "OpenCode prompt admission is unknown".into()
        }
    );
    assert_eq!(h.fake.count("prompt"), 1);
    h.settle().await;
    assert_eq!(h.sink.count(is_finished), 0);
    assert_eq!(
        h.start_turn("hold").await,
        TurnStartResult::Declined {
            reason: "OpenCode admission requires session recovery".into()
        }
    );
    h.shutdown().await;
}

#[tokio::test]
async fn a_bare_compact_uses_summarize_and_completes_after_admission() {
    let h = start().await;
    let gate = h.fake.hold_prompt();
    let starting = h.spawn_turn("/compact");
    gate.reached().await;
    assert!(h.sink.events().is_empty());
    assert_eq!(h.fake.count("prompt"), 0);
    assert_eq!(
        h.fake.calls_of("summarize")[0],
        json!({"sessionID": h.engine_ref(), "providerID": "test", "modelID": "model", "auto": false})
    );
    gate.release();
    assert!(matches!(
        starting.await.unwrap(),
        TurnStartResult::Accepted { .. }
    ));
    assert_eq!(h.sink.finished().await, TurnOutcome::Done);
    assert_eq!(h.sink.items("compaction").len(), 1);
    h.shutdown().await;
}

#[tokio::test]
async fn shutdown_releases_a_stalled_compaction_admission_without_a_late_acceptance() {
    let h = start().await;
    let gate = h.fake.hold_prompt();
    let starting = h.spawn_turn("/compact");
    gate.reached().await;
    h.shutdown().await;
    let result = tokio::time::timeout(WAIT, starting)
        .await
        .expect("admission not released")
        .unwrap();
    assert_eq!(
        result,
        TurnStartResult::Unknown {
            reason: "OpenCode prompt admission is unknown".into()
        }
    );
    let count = h.sink.events().len();
    gate.release();
    tokio::time::sleep(Duration::from_millis(40)).await;
    assert_eq!(h.sink.events().len(), count);
    assert_eq!(h.sink.count(is_finished), 0);
}

#[tokio::test]
async fn a_definite_prompt_rejection_is_declined_and_permits_a_later_turn() {
    let h = start().await;
    assert_eq!(
        h.start_turn("reject-prompt").await,
        TurnStartResult::Declined {
            reason: "OpenCode declined the prompt".into()
        }
    );
    assert!(matches!(
        h.start_turn("hold").await,
        TurnStartResult::Accepted { .. }
    ));
    h.shutdown().await;
}

#[tokio::test]
async fn a_busy_native_session_goat_does_not_own_refuses_the_turn() {
    let h = start().await;
    h.fake.set_status(&h.engine_ref(), "busy");
    assert!(matches!(
        h.start_turn("hold").await,
        TurnStartResult::RefusedUnowned { .. }
    ));
    assert_eq!(h.fake.count("prompt"), 0);
    h.shutdown().await;
}

#[tokio::test]
async fn invalid_starts_are_declined_before_any_request() {
    let h = start().await;
    let mode = settings_for("test/model", RuntimeMode::ApprovalRequired);
    assert_eq!(
        h.session.start_turn(input("x"), mode).await,
        TurnStartResult::Declined {
            reason: "OpenCode cannot switch runtime mode in a session".into()
        }
    );
    let bad_model = settings_for("model-without-provider", RuntimeMode::FullAccess);
    assert_eq!(
        h.session.start_turn(input("x"), bad_model).await,
        TurnStartResult::Declined {
            reason: "OpenCode model must use provider/model format".into()
        }
    );
    assert_eq!(
        h.session.start_turn(input(""), settings()).await,
        TurnStartResult::Declined {
            reason: "OpenCode requires text or an attachment".into()
        }
    );
    assert_eq!(h.fake.count("prompt"), 0);
    let turn = h.turn("hold").await;
    assert_eq!(
        h.start_turn("again").await,
        TurnStartResult::Declined {
            reason: "a turn is already running".into()
        }
    );
    h.session.interrupt(&turn).await.unwrap();
    h.shutdown().await;
    assert_eq!(
        h.start_turn("after").await,
        TurnStartResult::Declined {
            reason: "OpenCode session is closed".into()
        }
    );
}

#[tokio::test]
async fn an_uncertain_steer_cannot_be_resent_as_a_later_turn() {
    let h = start().await;
    let turn = h.turn("hold").await;
    h.busy().await;
    assert!(matches!(
        h.session.steer(&turn, input_id("s", "fail-prompt")).await,
        SteerResult::Unknown { .. }
    ));
    h.session.interrupt(&turn).await.unwrap();
    h.sink.finished().await;
    assert!(matches!(
        h.start_turn("hold again").await,
        TurnStartResult::Declined { .. }
    ));
    h.shutdown().await;
}

#[tokio::test]
async fn an_uncertain_steer_followed_by_native_idle_ends_the_turn_visibly() {
    let h = start().await;
    let turn = h.turn("hold").await;
    h.busy().await;
    assert!(matches!(
        h.session
            .steer(&turn, input_id("unknown", "fail-prompt"))
            .await,
        SteerResult::Unknown { .. }
    ));
    h.idle().await;
    assert_eq!(
        h.sink.finished().await,
        TurnOutcome::Failed {
            reason: "OpenCode steering admission could not be confirmed".into()
        }
    );
    assert_eq!(h.sink.count(is_steer), 0);
    h.shutdown().await;
}

#[tokio::test]
async fn an_idle_before_an_uncertain_steer_reply_is_reconciled_after_the_reply() {
    let h = start().await;
    let turn = h.turn("hold").await;
    h.busy().await;
    let gate = h.fake.hold_prompt();
    let steering = h.spawn_steer(&turn, "unknown", "fail-prompt");
    gate.reached().await;
    h.idle().await;
    gate.release();
    assert!(matches!(
        steering.await.unwrap(),
        SteerResult::Unknown { .. }
    ));
    assert!(failed(&h.sink.finished().await));
    assert_eq!(h.sink.count(is_steer), 0);
    h.shutdown().await;
}

#[tokio::test]
async fn native_activity_after_an_early_idle_supersedes_it_before_an_uncertain_steer_reply() {
    let h = start().await;
    let turn = h.turn("hold").await;
    h.busy().await;
    let gate = h.fake.hold_prompt();
    let steering = h.spawn_steer(&turn, "unknown", "fail-prompt");
    gate.reached().await;
    h.idle().await;
    h.send(
        "session.status",
        json!({"sessionID": h.engine_ref(), "status": {"type": "busy"}}),
    )
    .await;
    gate.release();
    assert!(matches!(
        steering.await.unwrap(),
        SteerResult::Unknown { .. }
    ));
    h.settle().await;
    assert_eq!(h.sink.count(is_finished), 0);
    h.idle().await;
    assert!(failed(&h.sink.finished().await));
    h.shutdown().await;
}

#[tokio::test]
async fn a_steer_observed_before_its_reply_stays_unknown_after_an_early_failure() {
    let h = start().await;
    let turn = h.turn("hold").await;
    h.busy().await;
    let gate = h.fake.hold_prompt();
    let steering = h.spawn_steer(&turn, "steer-early", "unread-steer");
    gate.reached().await;
    let message = h.last_prompt_id();
    let session = h.engine_ref();
    h.send("message.updated", json!({"sessionID": session, "info": {"id": message, "sessionID": session, "role": "user", "time": {"created": 1}}})).await;
    h.send("session.error", json!({"sessionID": session, "error": {"name": "UnknownError", "data": {"message": "synthetic"}}})).await;
    assert!(failed(&h.sink.finished().await));
    assert_eq!(h.sink.count(is_finished), 1);
    assert_eq!(h.sink.count(is_steer), 0);
    let count = h.sink.events().len();
    gate.release();
    assert!(matches!(
        steering.await.unwrap(),
        SteerResult::Unknown { .. }
    ));
    h.settle().await;
    assert_eq!(h.sink.events().len(), count);
    h.shutdown().await;
}

#[tokio::test]
async fn a_late_steer_during_descendant_cleanup_stays_unknown_after_failure() {
    let h = start().await;
    h.fake.set_children(&h.engine_ref(), &["child-1"]);
    let child = h.fake.hold_abort("child-1");
    let turn = h.turn("hold").await;
    h.busy().await;
    let gate = h.fake.hold_prompt();
    let steering = h.spawn_steer(&turn, "late-steer", "unread-steer");
    gate.reached().await;
    let stopping = h.spawn_interrupt(&turn);
    child.reached().await;
    h.send("session.error", json!({"sessionID": h.engine_ref(), "error": {"name": "UnknownError", "data": {"message": "synthetic"}}})).await;
    h.settle().await;
    gate.release();
    assert!(matches!(
        steering.await.unwrap(),
        SteerResult::Unknown { .. }
    ));
    assert_eq!(h.sink.count(is_finished), 0);
    child.release();
    stopping.await.unwrap().unwrap();
    h.send(
        "session.status",
        json!({"sessionID": h.engine_ref(), "status": {"type": "idle"}}),
    )
    .await;
    h.settle().await;
    assert_eq!(h.sink.count(is_steer), 0);
    assert_eq!(h.sink.outcomes().len(), 1);
    assert!(failed(&h.sink.outcomes()[0]));
    h.shutdown().await;
}

#[tokio::test]
async fn a_terminal_provider_failure_invalidates_a_stalled_steer() {
    let h = start().await;
    let turn = h.turn("hold").await;
    h.busy().await;
    let gate = h.fake.hold_prompt();
    let steering = h.spawn_steer(&turn, "stalled", "unread-steer");
    gate.reached().await;
    h.send("session.error", json!({"sessionID": h.engine_ref(), "error": {"name": "UnknownError", "data": {"message": "synthetic"}}})).await;
    assert!(failed(&h.sink.finished().await));
    assert!(matches!(
        steering.await.unwrap(),
        SteerResult::Unknown { .. }
    ));
    gate.release();
    h.shutdown().await;
}

#[tokio::test]
async fn a_server_crash_cancels_an_unread_accepted_steer_before_the_turn_fails() {
    let h = start().await;
    let turn = h.turn("hold").await;
    h.busy().await;
    assert_eq!(
        h.session
            .steer(&turn, input_id("steer-crash", "unread-steer"))
            .await,
        SteerResult::Accepted
    );
    h.server.crash();
    h.sink
        .wait(|events| {
            events
                .iter()
                .any(|event| matches!(event, Ev::Exited { .. }))
        })
        .await;
    let settled = h.sink.position(is_steer).unwrap();
    assert!(settled < h.sink.position(is_finished).unwrap());
    assert!(matches!(
        &h.sink.events()[settled],
        Ev::Steer {
            status: SteerStatus::Cancelled { .. },
            ..
        }
    ));
    assert_eq!(
        h.sink.outcomes(),
        vec![TurnOutcome::Failed {
            reason: "OpenCode server exited".into()
        }]
    );
    assert_eq!(
        h.sink.events().last(),
        Some(&Ev::Exited {
            reason: "OpenCode server exited".into()
        })
    );
    h.shutdown().await;
}

#[tokio::test]
async fn one_server_crash_does_not_fail_another_session() {
    let first = start().await;
    let second = start().await;
    first.server.crash();
    first
        .sink
        .wait(|events| {
            events
                .iter()
                .any(|event| matches!(event, Ev::Exited { .. }))
        })
        .await;
    assert_eq!(
        first.sink.events(),
        vec![Ev::Exited {
            reason: "OpenCode server exited".into()
        }]
    );
    second.settle().await;
    assert!(second.sink.events().is_empty());
    assert!(matches!(
        second.start_turn("hold").await,
        TurnStartResult::Accepted { .. }
    ));
    first.shutdown().await;
    second.shutdown().await;
}
