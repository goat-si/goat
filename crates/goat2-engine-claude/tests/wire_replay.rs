//! Claude 2.1.332 wire behaviour v1's SDK-level transcripts do not carry: AskUserQuestion,
//! ExitPlanMode, `command_lifecycle` steering, model and mode changes, a withdrawn approval, and a
//! real logged-out capture.

mod support;

use goat2_contracts::{
    AssistantMessagePhase, RequestKind, RequestOutcome, RuntimeMode, TurnItemBody, TurnItemStatus,
};
use goat2_engine_api::{
    EngineEvent, EngineHandle, EngineInput, RequestAnswer, SteerResult, SteerStatus, TurnOutcome,
    TurnStartResult,
};
use serde_json::{Map, Value, json};
use support::*;

const MODEL: &str = "claude-sonnet-5-5";

fn input(text: &str) -> Vec<EngineInput> {
    vec![EngineInput {
        authored_text: None,
        authored_range: None,
        source_range: None,
        native_skills: None,
        kind: goat2_engine_api::EngineInputKind::Prompt,
        input_id: goat2_contracts::InputId::from("input-1"),
        text: text.to_string(),
        attachments: Vec::new(),
    }]
}

async fn turn(handle: &EngineHandle, text: &str, model: &str, mode: RuntimeMode) -> String {
    match handle
        .session
        .start_turn(input(text), &settings(model, mode))
        .await
    {
        TurnStartResult::Accepted { turn_id } => turn_id,
        other => panic!("turn not accepted: {other:?}"),
    }
}

fn answers(events: &[EngineEvent], phase: AssistantMessagePhase) -> Vec<String> {
    events
        .iter()
        .filter_map(|event| match event {
            EngineEvent::ItemCompleted { item, .. } => match &item.body {
                TurnItemBody::AssistantMessage {
                    phase: Some(p),
                    text,
                    ..
                } if *p == phase => Some(text.clone()),
                _ => None,
            },
            _ => None,
        })
        .collect()
}

fn assert_no_steer_written(run: &Run) {
    assert!(
        !run.stdin_frames().iter().any(|f| f["priority"] == "next"),
        "a steer frame reached the CLI"
    );
}

fn finished(events: &[EngineEvent]) -> TurnOutcome {
    match events.last() {
        Some(EngineEvent::TurnFinished { outcome, .. }) => outcome.clone(),
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn ask_user_question_is_a_question_request() {
    let run = Run::new("wire/ask_user_question.ndjson");
    let mut handle = run.start(MODEL, RuntimeMode::ApprovalRequired, None).await;
    let turn_id = turn(
        &handle,
        "Ask me which color.",
        MODEL,
        RuntimeMode::ApprovalRequired,
    )
    .await;
    let events = until(&mut handle, |e| {
        matches!(e, EngineEvent::RequestOpened { .. })
    })
    .await;
    let Some(EngineEvent::RequestOpened {
        turn_id: opened_turn,
        key,
        kind,
        item_id,
        item,
        summary,
    }) = events.last().cloned()
    else {
        unreachable!()
    };
    assert_eq!(opened_turn, turn_id);
    assert_eq!(kind, RequestKind::Question);
    assert_eq!(summary, "Which color?");
    assert_eq!(item_id.unwrap().as_str(), "toolu_ask1");
    let item = item.unwrap();
    assert_eq!(item.status, TurnItemStatus::Waiting);
    let TurnItemBody::UserInputRequest {
        questions,
        request_id,
        restart_message_eligible,
    } = &item.body
    else {
        panic!("{:?}", item.body)
    };
    assert_eq!(request_id.as_str(), "toolu_ask1");
    assert_eq!(*restart_message_eligible, Some(true));
    assert_eq!(questions.len(), 1);
    assert_eq!(questions[0].id, "Which color?");
    assert_eq!(questions[0].header, "Color");
    assert_eq!(questions[0].options[0].label, "Red");
    assert_eq!(questions[0].options[0].description, "Warm");
    assert_eq!(questions[0].multi_select, Some(false));
    let mut picked = Map::new();
    picked.insert("Which color?".into(), json!(["Red"]));
    handle
        .session
        .answer_request(
            &key,
            RequestAnswer {
                outcome: RequestOutcome::Answered,
                text: None,
                answers: Some(picked),
            },
        )
        .await
        .unwrap();
    let rest = until_finished(&mut handle).await;
    assert_eq!(finished(&rest), TurnOutcome::Done);
    assert_eq!(
        answers(&rest, AssistantMessagePhase::FinalAnswer),
        vec!["You picked Red."]
    );
    // Answering again: the request is gone.
    assert!(
        handle
            .session
            .answer_request(
                &key,
                RequestAnswer {
                    outcome: RequestOutcome::Cancel,
                    text: None,
                    answers: None
                }
            )
            .await
            .is_err()
    );
    handle.session.shutdown().await;
    run.assert_replayed(1);
}

#[tokio::test]
async fn exit_plan_mode_records_the_plan_and_stops() {
    let run = Run::new("wire/exit_plan_mode.ndjson");
    let mut handle = run.start(MODEL, RuntimeMode::ApprovalRequired, None).await;
    turn(
        &handle,
        "Plan the fix.",
        MODEL,
        RuntimeMode::ApprovalRequired,
    )
    .await;
    let events = until_finished(&mut handle).await;
    assert_eq!(finished(&events), TurnOutcome::Done);
    let plan = events.iter().find_map(|e| match e {
        EngineEvent::ItemCompleted { item, .. } => match &item.body {
            TurnItemBody::ProposedPlan { markdown, .. } => Some(markdown.clone()),
            _ => None,
        },
        _ => None,
    });
    assert_eq!(plan.as_deref(), Some("1. Read the code\n2. Fix the test"));
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, EngineEvent::RequestOpened { .. })),
        "the plan is not a request"
    );
    assert_eq!(
        answers(&events, AssistantMessagePhase::Commentary),
        vec!["Here is my plan."]
    );
    assert_eq!(
        answers(&events, AssistantMessagePhase::FinalAnswer),
        vec!["Waiting for your go-ahead."]
    );
    handle.session.shutdown().await;
    run.assert_replayed(1);
}

#[tokio::test]
async fn steer_acknowledged_by_lifecycle_continues_past_claudes_result() {
    let run = Run::new("wire/lifecycle_steer.ndjson");
    let mut handle = run.start(MODEL, RuntimeMode::FullAccess, None).await;
    let turn_id = turn(&handle, "Count to three.", MODEL, RuntimeMode::FullAccess).await;
    // Wait until Claude is running the turn, as a person would steer mid-turn.
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    let steer = handle
        .session
        .steer(&turn_id, input("Also say done."))
        .await;
    assert_eq!(steer, SteerResult::Accepted);
    let events = until_finished(&mut handle).await;
    assert_eq!(finished(&events), TurnOutcome::Done);
    let ends = events
        .iter()
        .filter(|e| matches!(e, EngineEvent::TurnFinished { .. }))
        .count();
    assert_eq!(ends, 1, "one GOAT turn across both Claude results");
    assert_eq!(
        steer_updates(&events),
        vec![(
            turn_id.clone(),
            vec!["input-1".to_string()],
            SteerStatus::Completed
        )],
        "the steer reports Completed once Claude started it"
    );
    assert_eq!(
        answers(&events, AssistantMessagePhase::Commentary),
        vec!["1, 2, 3."]
    );
    assert_eq!(
        answers(&events, AssistantMessagePhase::FinalAnswer),
        vec!["1, 2, 3. done"]
    );
    let stdin = run.stdin_frames();
    let steer_frame = stdin
        .iter()
        .find(|f| f["type"] == "user" && f["priority"] == "next")
        .expect("steer frame");
    assert_eq!(steer_frame["message"]["content"], "Also say done.");
    assert!(steer_frame["uuid"].is_string());
    handle.session.shutdown().await;
    run.assert_replayed(1);
}

#[tokio::test]
async fn steer_refused_by_claude_is_declined() {
    let run = Run::new("wire/lifecycle_steer_refused.ndjson");
    let mut handle = run.start(MODEL, RuntimeMode::FullAccess, None).await;
    let turn_id = turn(&handle, "Count to three.", MODEL, RuntimeMode::FullAccess).await;
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    let steer = handle.session.steer(&turn_id, input("Too late.")).await;
    assert!(matches!(steer, SteerResult::Declined { .. }), "{steer:?}");
    let events = until_finished(&mut handle).await;
    assert_eq!(finished(&events), TurnOutcome::Done);
    handle.session.shutdown().await;
    run.assert_replayed(1);
}

#[tokio::test]
async fn model_change_uses_set_model_and_mode_change_reopens() {
    let run = Run::new("wire/settings_change.ndjson");
    let mut handle = run.start(MODEL, RuntimeMode::ApprovalRequired, None).await;
    let session = handle.engine_ref.id.clone();
    turn(&handle, "one", MODEL, RuntimeMode::ApprovalRequired).await;
    assert_eq!(
        finished(&until_finished(&mut handle).await),
        TurnOutcome::Done
    );
    turn(
        &handle,
        "two",
        "claude-sonnet-5",
        RuntimeMode::ApprovalRequired,
    )
    .await;
    assert_eq!(
        finished(&until_finished(&mut handle).await),
        TurnOutcome::Done
    );
    turn(
        &handle,
        "three",
        "claude-sonnet-5",
        RuntimeMode::AutoAcceptEdits,
    )
    .await;
    let third = until_finished(&mut handle).await;
    assert_eq!(finished(&third), TurnOutcome::Done);
    assert_eq!(
        answers(&third, AssistantMessagePhase::FinalAnswer),
        vec!["three"]
    );
    assert!(
        !third
            .iter()
            .any(|e| matches!(e, EngineEvent::Exited { .. })),
        "a reopen is not an exit"
    );
    handle.session.shutdown().await;
    run.assert_replayed(2);
    let starts = run.starts();
    let args: Vec<String> = serde_json::from_value(starts[1]["args"].clone()).unwrap();
    assert!(args.contains(&format!("--resume={session}")));
    assert!(
        args.windows(2)
            .any(|w| w[0] == "--permission-mode" && w[1] == "acceptEdits")
    );
}

#[tokio::test]
async fn interrupt_withdraws_a_pending_approval() {
    let run = Run::new("wire/interrupt_pending_approval.ndjson");
    let mut factory = run.factory();
    factory.options.interrupt_settle_timeout = std::time::Duration::from_secs(30);
    let mut handle = goat2_engine_api::EngineFactory::start(
        &factory,
        run.spec(MODEL, RuntimeMode::ApprovalRequired, None),
    )
    .await
    .unwrap();
    let turn_id = turn(
        &handle,
        "Run the tests.",
        MODEL,
        RuntimeMode::ApprovalRequired,
    )
    .await;
    let opened = until(&mut handle, |e| {
        matches!(e, EngineEvent::RequestOpened { .. })
    })
    .await;
    let Some(EngineEvent::RequestOpened { key, item, .. }) = opened.last().cloned() else {
        unreachable!()
    };
    match &item.unwrap().body {
        TurnItemBody::ApprovalRequest { prompt, reason, .. } => {
            assert_eq!(prompt.as_deref(), Some("npm test"));
            assert_eq!(reason.as_deref(), Some("Bash(npm test) requires approval"));
        }
        other => panic!("{other:?}"),
    }
    handle.session.interrupt(&turn_id).await.unwrap();
    let events = until_finished(&mut handle).await;
    assert!(
        events
            .iter()
            .any(|e| matches!(e, EngineEvent::RequestClosed { key: k } if *k == key)),
        "the withdrawn approval closes"
    );
    assert_eq!(finished(&events), TurnOutcome::Interrupted);
    handle.session.shutdown().await;
    run.assert_stopped_after_interrupt();
}

#[tokio::test]
async fn real_logged_out_capture_asks_for_sign_in() {
    let run = Run::new("wire/auth_failure_2_1_332.ndjson");
    let mut handle = run
        .start("haiku", RuntimeMode::ApprovalRequired, None)
        .await;
    let turn_id = match handle
        .session
        .start_turn(
            input("Say hi in three words."),
            &settings("haiku", RuntimeMode::ApprovalRequired),
        )
        .await
    {
        TurnStartResult::Accepted { turn_id } => turn_id,
        other => panic!("{other:?}"),
    };
    let events = until_finished(&mut handle).await;
    assert!(events.iter().any(|e| matches!(
        e,
        EngineEvent::AuthRequired { turn_id: Some(t), url: None, .. } if *t == turn_id
    )));
    let TurnOutcome::Failed { reason } = finished(&events) else {
        panic!("not failed")
    };
    assert!(reason.contains("claude auth login"), "{reason}");
    assert!(answers(&events, AssistantMessagePhase::FinalAnswer).is_empty());
    assert!(answers(&events, AssistantMessagePhase::Commentary).is_empty());
    handle.session.shutdown().await;
    run.assert_replayed(1);
}

#[tokio::test]
async fn a_crash_fails_the_turn_and_exits() {
    let run = Run::new("wire/crash_mid_turn.ndjson");
    let mut handle = run.start(MODEL, RuntimeMode::FullAccess, None).await;
    turn(&handle, "Work.", MODEL, RuntimeMode::FullAccess).await;
    let events = until_finished(&mut handle).await;
    let TurnOutcome::Failed { reason } = finished(&events) else {
        panic!("not failed: {events:?}")
    };
    assert_eq!(reason, "Claude exited: Error: fatal: out of memory");
    assert_eq!(
        answers(&events, AssistantMessagePhase::Commentary),
        vec!["Starting."],
        "text seen before the crash is kept"
    );
    match next(&mut handle).await {
        EngineEvent::Exited { reason } => assert!(reason.contains("out of memory"), "{reason}"),
        other => panic!("{other:?}"),
    }
    let after = handle
        .session
        .start_turn(input("again"), &settings(MODEL, RuntimeMode::FullAccess))
        .await;
    assert!(
        matches!(after, TurnStartResult::Declined { .. }),
        "{after:?}"
    );
    handle.session.shutdown().await;
}

/// Review finding 1 (v1 `ClaudeAdapterV2.ts:9755-9818`, `ClaudeStopTeardown.ts`): an interrupt
/// closes the CLI, so frames the stopped CLI would still send can never reach a later turn.
#[tokio::test]
async fn interrupt_closes_claude_so_a_later_turn_never_sees_the_stopped_turn() {
    let run = Run::new("wire/interrupt_late_frames.ndjson");
    let mut handle = run.start(MODEL, RuntimeMode::FullAccess, None).await;
    let turn_id = turn(&handle, "Work slowly.", MODEL, RuntimeMode::FullAccess).await;
    handle.session.interrupt(&turn_id).await.unwrap();
    let events = until_finished(&mut handle).await;
    assert_eq!(finished(&events), TurnOutcome::Interrupted);
    let after = handle
        .session
        .start_turn(input("Next."), &settings(MODEL, RuntimeMode::FullAccess))
        .await;
    assert!(
        !matches!(after, TurnStartResult::Accepted { .. }),
        "a turn started onto the stopped CLI: {after:?}"
    );
    match next(&mut handle).await {
        EngineEvent::Exited { .. } => {}
        other => panic!("expected Exited after the stop, got {other:?}"),
    }
    assert!(
        run.stdin_frames()
            .iter()
            .any(|f| f["request"]["subtype"] == "interrupt")
    );
    handle.session.shutdown().await;
}

/// Review finding 2: shutdown during a turn closes its requests and settles the turn before
/// `Exited`.
#[tokio::test]
async fn shutdown_settles_the_turn_and_its_requests_before_exited() {
    let run = Run::new("wire/interrupt_pending_approval.ndjson");
    let mut handle = run.start(MODEL, RuntimeMode::ApprovalRequired, None).await;
    let turn_id = turn(
        &handle,
        "Run the tests.",
        MODEL,
        RuntimeMode::ApprovalRequired,
    )
    .await;
    let opened = until(&mut handle, |e| {
        matches!(e, EngineEvent::RequestOpened { .. })
    })
    .await;
    let Some(EngineEvent::RequestOpened { key, .. }) = opened.last().cloned() else {
        unreachable!()
    };
    handle.session.shutdown().await;
    let mut rest = Vec::new();
    loop {
        let event = next(&mut handle).await;
        let exited = matches!(event, EngineEvent::Exited { .. });
        rest.push(event);
        if exited {
            break;
        }
    }
    let closed = rest
        .iter()
        .position(|e| matches!(e, EngineEvent::RequestClosed { key: k } if *k == key));
    let finished_at = rest
        .iter()
        .position(|e| matches!(e, EngineEvent::TurnFinished { turn_id: t, .. } if *t == turn_id));
    assert!(closed.is_some(), "approval not closed: {rest:?}");
    assert!(finished_at.is_some(), "turn not settled: {rest:?}");
    assert!(matches!(
        &rest[finished_at.unwrap()],
        EngineEvent::TurnFinished {
            outcome: TurnOutcome::Interrupted,
            ..
        }
    ));
    assert!(
        matches!(rest.last(), Some(EngineEvent::Exited { reason }) if reason == "shutdown"),
        "{rest:?}"
    );
}

/// Review finding 4: a steer sent before Claude's first `command_lifecycle` frame waits for it,
/// is written once the CLI shows it reports lifecycles, and still learns that Claude refused it,
/// so the host can queue it as a followup.
#[tokio::test]
async fn an_early_steer_refused_by_claude_is_declined() {
    let run = Run::new("wire/lifecycle_steer_early_refused.ndjson");
    let mut handle = run.start(MODEL, RuntimeMode::FullAccess, None).await;
    let turn_id = turn(&handle, "Count to three.", MODEL, RuntimeMode::FullAccess).await;
    let steer = handle.session.steer(&turn_id, input("Too early.")).await;
    assert!(matches!(steer, SteerResult::Declined { .. }), "{steer:?}");
    let events = until_finished(&mut handle).await;
    assert_eq!(finished(&events), TurnOutcome::Done);
    assert_eq!(
        answers(&events, AssistantMessagePhase::FinalAnswer),
        vec!["1, 2, 3."]
    );
    handle.session.shutdown().await;
    run.assert_replayed(1);
}

/// Review finding 5 (v1 `ClaudeAdapterV2.ts:2572-2574` keeps background subagents past root
/// settlement): a background subagent that finishes while the thread is idle completes on the
/// turn that started it.
#[tokio::test]
async fn an_idle_background_subagent_completes_on_its_own_turn() {
    let run = Run::new("wire/background_subagent_idle.ndjson");
    let mut handle = run.start(MODEL, RuntimeMode::FullAccess, None).await;
    let turn_id = turn(
        &handle,
        "Research in the background.",
        MODEL,
        RuntimeMode::FullAccess,
    )
    .await;
    let events = until_finished(&mut handle).await;
    assert_eq!(finished(&events), TurnOutcome::Done);
    let later = until(&mut handle, |e| {
        matches!(e, EngineEvent::ItemCompleted { .. })
    })
    .await;
    let Some(EngineEvent::ItemCompleted {
        turn_id: item_turn,
        item,
        ..
    }) = later.last()
    else {
        unreachable!()
    };
    assert_eq!(*item_turn, turn_id);
    assert_eq!(item.status, TurnItemStatus::Completed);
    match &item.body {
        TurnItemBody::Subagent { subagent_id, .. } => assert_eq!(subagent_id, "toolu_agent1"),
        other => panic!("{other:?}"),
    }
    handle.session.shutdown().await;
    run.assert_replayed(1);
}

/// Review finding 6: when Claude dies on its own, its process (group) is reaped before `Exited`.
#[cfg(unix)]
#[tokio::test]
async fn an_unexpected_exit_is_reaped_before_exited() {
    let run = Run::new("wire/crash_mid_turn.ndjson");
    let mut handle = run.start(MODEL, RuntimeMode::FullAccess, None).await;
    let pgid = handle.session.process_group_id().expect("pgid");
    turn(&handle, "Work.", MODEL, RuntimeMode::FullAccess).await;
    until(&mut handle, |e| matches!(e, EngineEvent::Exited { .. })).await;
    // SAFETY: signal 0 only checks whether the group still exists.
    let rc = unsafe { libc::kill(-pgid, 0) };
    let errno = std::io::Error::last_os_error().raw_os_error();
    assert!(
        rc == -1 && errno == Some(libc::ESRCH),
        "process group {pgid} still exists (rc {rc}, errno {errno:?})"
    );
    handle.session.shutdown().await;
}

/// Review round 2 finding 1: Claude's result settles the turn while the interrupt answer is still
/// on its way; no new turn may start on the process the interrupt is about to close.
#[tokio::test]
async fn no_turn_starts_while_an_interrupt_is_still_closing_claude() {
    let run = Run::new("wire/interrupt_reply_after_result.ndjson");
    let mut factory = run.factory();
    // The interrupt answer comes 800 ms after the result; the stop deadline must outlast it.
    factory.options.interrupt_settle_timeout = std::time::Duration::from_secs(5);
    let mut handle = goat2_engine_api::EngineFactory::start(
        &factory,
        run.spec(MODEL, RuntimeMode::FullAccess, None),
    )
    .await
    .unwrap();
    let turn_id = turn(&handle, "Work.", MODEL, RuntimeMode::FullAccess).await;
    let EngineHandle {
        session, events, ..
    } = &mut handle;
    let stop = session.interrupt(&turn_id);
    let next_turn = async {
        loop {
            let event = tokio::time::timeout(std::time::Duration::from_secs(10), events.recv())
                .await
                .expect("event within 10 s")
                .expect("events open");
            if matches!(event, EngineEvent::TurnFinished { .. }) {
                break;
            }
        }
        session
            .start_turn(input("Next."), &settings(MODEL, RuntimeMode::FullAccess))
            .await
    };
    let (stopped, started) = tokio::join!(stop, next_turn);
    stopped.unwrap();
    assert!(
        !matches!(started, TurnStartResult::Accepted { .. }),
        "a turn started on the process the interrupt closed: {started:?}"
    );
    handle.session.shutdown().await;
}

/// Review round 2 finding 2: when Claude refuses the interrupt, the turn goes on and its own
/// result decides the outcome.
#[tokio::test]
async fn a_refused_interrupt_leaves_the_turn_running() {
    let run = Run::new("wire/interrupt_refused.ndjson");
    let mut handle = run.start(MODEL, RuntimeMode::FullAccess, None).await;
    let turn_id = turn(&handle, "Work.", MODEL, RuntimeMode::FullAccess).await;
    let refused = handle.session.interrupt(&turn_id).await;
    assert!(refused.is_err(), "{refused:?}");
    let events = until_finished(&mut handle).await;
    assert_eq!(finished(&events), TurnOutcome::Done);
    assert_eq!(
        answers(&events, AssistantMessagePhase::FinalAnswer),
        vec!["All done."]
    );
    handle.session.shutdown().await;
    run.assert_replayed(1);
}

/// Review round 3 finding 1: Claude's result arrives first and its refusal of the interrupt after
/// it; the refused interrupt does not turn the finished work into an interrupted turn.
#[tokio::test]
async fn a_result_before_a_refused_interrupt_still_completes_the_turn() {
    let run = Run::new("wire/interrupt_result_then_refused.ndjson");
    let mut factory = run.factory();
    factory.options.interrupt_settle_timeout = std::time::Duration::from_secs(5);
    let mut handle = goat2_engine_api::EngineFactory::start(
        &factory,
        run.spec(MODEL, RuntimeMode::FullAccess, None),
    )
    .await
    .unwrap();
    let turn_id = turn(&handle, "Work.", MODEL, RuntimeMode::FullAccess).await;
    let refused = handle.session.interrupt(&turn_id).await;
    assert!(refused.is_err(), "{refused:?}");
    let events = until_finished(&mut handle).await;
    assert_eq!(finished(&events), TurnOutcome::Done);
    assert_eq!(
        answers(&events, AssistantMessagePhase::FinalAnswer),
        vec!["All done."]
    );
    handle.session.shutdown().await;
    run.assert_replayed(1);
}

/// Review round 3 finding 2: a shutdown that lands while a runtime-mode change is reopening
/// Claude ends the session for good; the reopen does not start a new process.
#[tokio::test]
async fn shutdown_during_a_reopen_starts_no_new_process() {
    let run = Run::new("wire/shutdown_during_reopen.ndjson");
    let mut handle = run.start(MODEL, RuntimeMode::ApprovalRequired, None).await;
    turn(&handle, "one", MODEL, RuntimeMode::ApprovalRequired).await;
    assert_eq!(
        finished(&until_finished(&mut handle).await),
        TurnOutcome::Done
    );
    let session = &handle.session;
    let full_access = settings(MODEL, RuntimeMode::FullAccess);
    let reopen = session.start_turn(input("two"), &full_access);
    let stop = async {
        // The old process takes 1.5 s to exit, so this lands while the reopen tears it down.
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        session.shutdown().await;
    };
    let (started, ()) = tokio::join!(reopen, stop);
    assert!(
        !matches!(started, TurnStartResult::Accepted { .. }),
        "a turn started after shutdown: {started:?}"
    );
    assert_eq!(
        run.starts().len(),
        1,
        "a new Claude process started after shutdown"
    );
}

/// Review round 3 finding 3 (v1 `ClaudeAdapterV2.ts:5241-5249`: completed alone is not proof of
/// acceptance): a steer Claude reports completed without starting stays pending, so the turn goes
/// on to the steer's own result.
#[tokio::test]
async fn a_steer_completed_without_starting_is_not_consumed() {
    let run = Run::new("wire/lifecycle_steer_completed_unstarted.ndjson");
    let mut handle = run.start(MODEL, RuntimeMode::FullAccess, None).await;
    let turn_id = turn(&handle, "Count to three.", MODEL, RuntimeMode::FullAccess).await;
    let steer = handle
        .session
        .steer(&turn_id, input("Also say done."))
        .await;
    assert_eq!(steer, SteerResult::Accepted);
    let events = until_finished(&mut handle).await;
    assert_eq!(finished(&events), TurnOutcome::Done);
    assert_eq!(
        answers(&events, AssistantMessagePhase::FinalAnswer),
        vec!["1, 2, 3. done"]
    );
    handle.session.shutdown().await;
    run.assert_replayed(1);
}

/// Review round 4 finding 1: a result held for a queued steer, released when Claude discards the
/// steer, still waits for the pending interrupt answer; a refusal leaves a completed turn.
#[tokio::test]
async fn a_steer_held_result_waits_for_the_interrupt_answer() {
    let run = Run::new("wire/steer_held_result_interrupt_refused.ndjson");
    let mut factory = run.factory();
    factory.options.interrupt_settle_timeout = std::time::Duration::from_secs(5);
    let mut handle = goat2_engine_api::EngineFactory::start(
        &factory,
        run.spec(MODEL, RuntimeMode::FullAccess, None),
    )
    .await
    .unwrap();
    let turn_id = turn(&handle, "Count to three.", MODEL, RuntimeMode::FullAccess).await;
    let steer = handle
        .session
        .steer(&turn_id, input("Also say done."))
        .await;
    assert_eq!(steer, SteerResult::Accepted);
    // The root result is held for the queued steer: its text goes out as commentary.
    until(&mut handle, |e| {
        matches!(e, EngineEvent::ItemCompleted { .. })
    })
    .await;
    let refused = handle.session.interrupt(&turn_id).await;
    assert!(refused.is_err(), "{refused:?}");
    let events = until_finished(&mut handle).await;
    assert_eq!(finished(&events), TurnOutcome::Done);
    handle.session.shutdown().await;
    run.assert_replayed(1);
}

fn input_as(id: &str, text: &str) -> Vec<EngineInput> {
    vec![EngineInput {
        authored_text: None,
        authored_range: None,
        source_range: None,
        native_skills: None,
        kind: goat2_engine_api::EngineInputKind::Prompt,
        input_id: goat2_contracts::InputId::from(id),
        text: text.to_string(),
        attachments: Vec::new(),
    }]
}

fn steer_updates(events: &[EngineEvent]) -> Vec<(String, Vec<String>, SteerStatus)> {
    events
        .iter()
        .filter_map(|e| match e {
            EngineEvent::SteerUpdated {
                turn_id,
                input_ids,
                status,
            } => Some((
                turn_id.clone(),
                input_ids.iter().map(|i| i.to_string()).collect(),
                status.clone(),
            )),
            _ => None,
        })
        .collect()
}

/// Owner decision 2026-11-29 (v1 `steer.updated`, ClaudeAdapterV2.ts:5223-5266): a steer Claude
/// queued (answered Accepted) and then discarded reports Cancelled with its own input ids, so the
/// host can requeue it.
#[tokio::test]
async fn a_queued_steer_claude_discards_is_reported_cancelled() {
    let run = Run::new("wire/steer_queued_then_discarded.ndjson");
    let mut handle = run.start(MODEL, RuntimeMode::FullAccess, None).await;
    let turn_id = turn(&handle, "Count to three.", MODEL, RuntimeMode::FullAccess).await;
    let steer = handle
        .session
        .steer(&turn_id, input_as("steer-input", "Also say done."))
        .await;
    assert_eq!(steer, SteerResult::Accepted);
    let events = until_finished(&mut handle).await;
    assert_eq!(finished(&events), TurnOutcome::Done);
    let updates = steer_updates(&events);
    assert_eq!(updates.len(), 1, "{updates:?}");
    assert_eq!(updates[0].0, turn_id);
    assert_eq!(updates[0].1, vec!["steer-input".to_string()]);
    assert!(
        matches!(&updates[0].2, SteerStatus::Cancelled { reason } if reason.contains("discarded")),
        "{updates:?}"
    );
    handle.session.shutdown().await;
    run.assert_replayed(1);
}

/// An accepted steer still unread when Claude exits reports Cancelled before the turn settles.
#[tokio::test]
async fn an_accepted_steer_unread_at_exit_is_reported_cancelled() {
    let run = Run::new("wire/steer_unread_at_exit.ndjson");
    let mut handle = run.start(MODEL, RuntimeMode::FullAccess, None).await;
    let turn_id = turn(&handle, "Count to three.", MODEL, RuntimeMode::FullAccess).await;
    let steer = handle
        .session
        .steer(&turn_id, input_as("steer-input", "Also say done."))
        .await;
    assert_eq!(steer, SteerResult::Accepted);
    let events = until(&mut handle, |e| matches!(e, EngineEvent::Exited { .. })).await;
    let updates = steer_updates(&events);
    assert_eq!(updates.len(), 1, "{updates:?}");
    assert_eq!(updates[0].1, vec!["steer-input".to_string()]);
    assert!(matches!(updates[0].2, SteerStatus::Cancelled { .. }));
    let cancelled_at = events
        .iter()
        .position(|e| matches!(e, EngineEvent::SteerUpdated { .. }))
        .unwrap();
    let finished_at = events
        .iter()
        .position(|e| matches!(e, EngineEvent::TurnFinished { .. }))
        .expect("turn settled");
    assert!(cancelled_at < finished_at);
    handle.session.shutdown().await;
}

/// Review round 5 finding 1 (v1 `ClaudeAdapterV2.ts:5237-5256`: each steer is read on its own
/// `started` or echo): of two queued steers only the started one completes; the other, later
/// discarded, is cancelled and never reported read.
#[tokio::test]
async fn only_the_started_steer_of_two_is_reported_completed() {
    let run = Run::new("wire/two_steers_one_started.ndjson");
    let mut handle = run.start(MODEL, RuntimeMode::FullAccess, None).await;
    let turn_id = turn(&handle, "Count to three.", MODEL, RuntimeMode::FullAccess).await;
    let first = handle
        .session
        .steer(&turn_id, input_as("steer-a", "First steer."))
        .await;
    let second = handle
        .session
        .steer(&turn_id, input_as("steer-b", "Second steer."))
        .await;
    assert_eq!(
        (first, second),
        (SteerResult::Accepted, SteerResult::Accepted)
    );
    let events = until_finished(&mut handle).await;
    assert_eq!(finished(&events), TurnOutcome::Done);
    let updates: Vec<(Vec<String>, bool)> = steer_updates(&events)
        .into_iter()
        .map(|(_, ids, status)| (ids, status == SteerStatus::Completed))
        .collect();
    assert_eq!(
        updates,
        vec![
            (vec!["steer-a".to_string()], true),
            (vec!["steer-b".to_string()], false),
        ]
    );
    handle.session.shutdown().await;
    run.assert_replayed(1);
}

/// Review round 5 finding 2: a steer Claude started is read for good; a later discard of it does
/// not cancel (and so requeue) it.
#[tokio::test]
async fn a_discard_after_start_does_not_cancel_a_read_steer() {
    let run = Run::new("wire/steer_started_then_discarded.ndjson");
    let mut handle = run.start(MODEL, RuntimeMode::FullAccess, None).await;
    let turn_id = turn(&handle, "Count to three.", MODEL, RuntimeMode::FullAccess).await;
    let steer = handle
        .session
        .steer(&turn_id, input_as("steer-a", "Also say done."))
        .await;
    assert_eq!(steer, SteerResult::Accepted);
    let events = until_finished(&mut handle).await;
    assert_eq!(
        steer_updates(&events),
        vec![(
            turn_id.clone(),
            vec!["steer-a".to_string()],
            SteerStatus::Completed
        )]
    );
    handle.session.shutdown().await;
    run.assert_replayed(1);
}

/// Review round 5 finding 3: Claude starts the steer and finishes the turn before `steer`
/// returns; the steer's outcome still goes out before the turn ends.
#[tokio::test]
async fn a_steer_read_before_steer_returns_reports_before_the_turn_ends() {
    let run = Run::new("wire/steer_burst_finishes_turn.ndjson");
    let mut handle = run.start(MODEL, RuntimeMode::FullAccess, None).await;
    let turn_id = turn(&handle, "Count to three.", MODEL, RuntimeMode::FullAccess).await;
    let steer = handle
        .session
        .steer(&turn_id, input_as("steer-a", "Also say done."))
        .await;
    assert_eq!(steer, SteerResult::Accepted);
    let events = until_finished(&mut handle).await;
    let completed_at = events.iter().position(|e| {
        matches!(
            e,
            EngineEvent::SteerUpdated {
                status: SteerStatus::Completed,
                ..
            }
        )
    });
    assert!(
        completed_at.is_some(),
        "no Completed before TurnFinished: {events:?}"
    );
    handle.session.shutdown().await;
    run.assert_replayed(1);
}

/// Review round 6 finding 1: Claude's stdout closes while its stderr stays open, and a
/// runtime-mode reopen replaces the process during the stderr wait; the old reader must not
/// settle the new session.
#[tokio::test]
async fn a_stale_eof_does_not_settle_the_reopened_session() {
    let run = Run::new("wire/stale_eof_across_reopen.ndjson");
    let mut handle = run.start(MODEL, RuntimeMode::ApprovalRequired, None).await;
    turn(&handle, "one", MODEL, RuntimeMode::ApprovalRequired).await;
    assert_eq!(
        finished(&until_finished(&mut handle).await),
        TurnOutcome::Done
    );
    turn(&handle, "two", MODEL, RuntimeMode::FullAccess).await;
    let events = until_finished(&mut handle).await;
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, EngineEvent::Exited { .. })),
        "the old process's exit settled the reopened session: {events:?}"
    );
    assert_eq!(finished(&events), TurnOutcome::Done);
    assert_eq!(
        answers(&events, AssistantMessagePhase::FinalAnswer),
        vec!["two"]
    );
    handle.session.shutdown().await;
}

/// Review round 6 finding 2, now under the owner's no-lifecycle rule: on a CLI known to send no
/// `command_lifecycle`, even a steer larger than a pipe buffer is Declined before any write, so
/// it is neither reported nor sent.
#[tokio::test]
async fn a_large_steer_on_a_cli_without_lifecycle_is_declined_unwritten() {
    let run = Run::new("wire/steer_write_blocked_turn_ends.ndjson");
    let mut handle = run.start(MODEL, RuntimeMode::FullAccess, None).await;
    let turn_id = turn(&handle, "Work.", MODEL, RuntimeMode::FullAccess).await;
    // system:init arrives first, so the driver knows this CLI sends no lifecycle frames.
    tokio::time::sleep(std::time::Duration::from_millis(150)).await;
    // Larger than a pipe buffer: the write blocks while the CLI is not reading.
    let big = "x".repeat(512 * 1024);
    let EngineHandle {
        session, events, ..
    } = &mut handle;
    let steer = session.steer(&turn_id, input_as("steer-big", &big));
    let collect = async {
        let mut seen = Vec::new();
        loop {
            let event = tokio::time::timeout(std::time::Duration::from_secs(10), events.recv())
                .await
                .expect("event within 10 s")
                .expect("events open");
            let exited = matches!(event, EngineEvent::Exited { .. });
            seen.push(event);
            if exited {
                return seen;
            }
        }
    };
    let (steered, seen) = tokio::join!(steer, collect);
    assert!(
        matches!(steered, SteerResult::Declined { .. }),
        "{steered:?}"
    );
    assert!(
        steer_updates(&seen).is_empty(),
        "an unwritten steer was reported: {:?}",
        steer_updates(&seen)
    );
    handle.session.shutdown().await;
    assert_no_steer_written(&run);
}

/// Review round 6 finding 3: a lifecycle CLI queued the steer and finished the turn without
/// starting or echoing it; the steer was not read, so it is Cancelled (the host requeues it).
#[tokio::test]
async fn a_queued_steer_left_unstarted_by_a_successful_turn_is_cancelled() {
    let run = Run::new("wire/steer_queued_success_without_start.ndjson");
    let mut handle = run.start(MODEL, RuntimeMode::FullAccess, None).await;
    let turn_id = turn(&handle, "Count to three.", MODEL, RuntimeMode::FullAccess).await;
    let steer = handle
        .session
        .steer(&turn_id, input_as("steer-a", "Also say done."))
        .await;
    assert_eq!(steer, SteerResult::Accepted);
    let events = until_finished(&mut handle).await;
    assert_eq!(finished(&events), TurnOutcome::Done);
    let updates = steer_updates(&events);
    assert_eq!(updates.len(), 1, "{updates:?}");
    assert!(
        matches!(updates[0].2, SteerStatus::Cancelled { .. }),
        "{updates:?}"
    );
    handle.session.shutdown().await;
    run.assert_replayed(1);
}

/// Review round 7 finding 1, now under the owner's no-lifecycle rule: a steer sent before the
/// CLI's first frame waits for it; the first frame shows no `command_lifecycle`, so the steer is
/// Declined and never written.
#[tokio::test]
async fn a_steer_before_the_first_frame_of_a_cli_without_lifecycle_is_declined_unwritten() {
    let run = Run::new("wire/steer_blocked_before_first_frame.ndjson");
    let mut handle = run.start(MODEL, RuntimeMode::FullAccess, None).await;
    let turn_id = turn(&handle, "Work.", MODEL, RuntimeMode::FullAccess).await;
    let big = "x".repeat(512 * 1024);
    let EngineHandle {
        session, events, ..
    } = &mut handle;
    let steer = session.steer(&turn_id, input_as("steer-big", &big));
    let collect = async {
        let mut seen = Vec::new();
        loop {
            let event = tokio::time::timeout(std::time::Duration::from_secs(10), events.recv())
                .await
                .expect("event within 10 s")
                .expect("events open");
            let exited = matches!(event, EngineEvent::Exited { .. });
            seen.push(event);
            if exited {
                return seen;
            }
        }
    };
    let (steered, seen) = tokio::join!(steer, collect);
    assert!(
        matches!(steered, SteerResult::Declined { .. }),
        "{steered:?}"
    );
    assert!(
        steer_updates(&seen).is_empty(),
        "an unwritten steer was reported: {:?}",
        steer_updates(&seen)
    );
    handle.session.shutdown().await;
    assert_no_steer_written(&run);
}

/// Review round 7 finding 2: a frame the old process sent is received, then held (frame hook)
/// while a runtime-mode reopen replaces the process; it must not land in the new session.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_old_frame_held_across_a_reopen_is_dropped() {
    let run = Run::new("wire/stale_frame_across_reopen.ndjson");
    let mut factory = run.factory();
    // The hook reports when it holds the old frame and keeps it until the reopen is done.
    let (held_tx, held_rx) = std::sync::mpsc::channel::<()>();
    let (go_tx, go_rx) = std::sync::mpsc::channel::<()>();
    let held_tx = std::sync::Mutex::new(held_tx);
    let go_rx = std::sync::Mutex::new(go_rx);
    factory.options.frame_hook = Some(std::sync::Arc::new(move |generation, line: &str| {
        if generation == 1 && line.contains("stale-marker") {
            let _ = held_tx.lock().unwrap().send(());
            let _ = go_rx
                .lock()
                .unwrap()
                .recv_timeout(std::time::Duration::from_secs(10));
        }
    }));
    let mut handle = goat2_engine_api::EngineFactory::start(
        &factory,
        run.spec(MODEL, RuntimeMode::ApprovalRequired, None),
    )
    .await
    .unwrap();
    turn(&handle, "one", MODEL, RuntimeMode::ApprovalRequired).await;
    assert_eq!(
        finished(&until_finished(&mut handle).await),
        TurnOutcome::Done
    );
    tokio::task::spawn_blocking(move || held_rx.recv_timeout(std::time::Duration::from_secs(10)))
        .await
        .unwrap()
        .expect("the old frame is held");
    turn(&handle, "two", MODEL, RuntimeMode::FullAccess).await;
    go_tx.send(()).unwrap();
    let events = until_finished(&mut handle).await;
    let texts: Vec<String> = [
        AssistantMessagePhase::Commentary,
        AssistantMessagePhase::FinalAnswer,
    ]
    .into_iter()
    .flat_map(|phase| answers(&events, phase))
    .collect();
    assert!(
        !texts.iter().any(|t| t.contains("stale-marker")),
        "an old process frame landed in the reopened session: {texts:?}"
    );
    assert_eq!(
        answers(&events, AssistantMessagePhase::FinalAnswer),
        vec!["two"]
    );
    handle.session.shutdown().await;
}

/// Review round 8 finding 1 (v1 `ClaudeAdapterV2.ts:5237-5256`: a uuid echo is acceptance): the
/// result echoes the steer before any lifecycle frame for it; the steer is accepted and read.
#[tokio::test]
async fn a_steer_echoed_by_the_result_before_its_lifecycle_is_accepted() {
    let run = Run::new("wire/steer_echoed_before_lifecycle.ndjson");
    let mut handle = run.start(MODEL, RuntimeMode::FullAccess, None).await;
    let turn_id = turn(&handle, "Count to three.", MODEL, RuntimeMode::FullAccess).await;
    let steer = handle
        .session
        .steer(&turn_id, input_as("steer-a", "Also say done."))
        .await;
    assert_eq!(steer, SteerResult::Accepted);
    let events = until_finished(&mut handle).await;
    assert_eq!(finished(&events), TurnOutcome::Done);
    assert_eq!(
        steer_updates(&events),
        vec![(
            turn_id.clone(),
            vec!["steer-a".to_string()],
            SteerStatus::Completed
        )]
    );
    handle.session.shutdown().await;
    run.assert_replayed(1);
}

/// Review round 9 finding 1: on a lifecycle CLI the turn ends while the steer's write is blocked,
/// then the write lands. Claude may run it as its own prompt, so the answer is Unknown (never
/// Declined, which would requeue it), and no status is reported for it.
#[tokio::test]
async fn a_steer_written_after_its_turn_ended_is_unknown() {
    let run = Run::new("wire/steer_write_lands_after_turn.ndjson");
    let mut handle = run.start(MODEL, RuntimeMode::FullAccess, None).await;
    let turn_id = turn(&handle, "Work.", MODEL, RuntimeMode::FullAccess).await;
    // command_lifecycle for the root prompt arrives first: the CLI reports lifecycles.
    tokio::time::sleep(std::time::Duration::from_millis(150)).await;
    let big = "x".repeat(512 * 1024);
    let EngineHandle {
        session, events, ..
    } = &mut handle;
    let steer = session.steer(&turn_id, input_as("steer-big", &big));
    let collect = async {
        let mut seen = Vec::new();
        loop {
            let event = tokio::time::timeout(std::time::Duration::from_secs(10), events.recv())
                .await
                .expect("event within 10 s")
                .expect("events open");
            let done = matches!(event, EngineEvent::TurnFinished { .. });
            seen.push(event);
            if done {
                return seen;
            }
        }
    };
    let (steered, seen) = tokio::join!(steer, collect);
    assert!(
        matches!(steered, SteerResult::Unknown { .. }),
        "{steered:?}"
    );
    assert_eq!(finished(&seen), TurnOutcome::Done);
    assert!(
        steer_updates(&seen).is_empty(),
        "{:?}",
        steer_updates(&seen)
    );
    handle.session.shutdown().await;
    run.assert_replayed(1);
}

/// Review round 10 finding 1: Claude reads the steer and crashes before acknowledging it. The exit
/// does not show it went unread, so the answer is Unknown (Declined would requeue it).
#[tokio::test]
async fn a_written_steer_without_a_verdict_at_exit_is_unknown() {
    let run = Run::new("wire/steer_read_then_crash.ndjson");
    let mut handle = run.start(MODEL, RuntimeMode::FullAccess, None).await;
    let turn_id = turn(&handle, "Work.", MODEL, RuntimeMode::FullAccess).await;
    let steer = handle
        .session
        .steer(&turn_id, input_as("steer-a", "Also this."))
        .await;
    assert!(matches!(steer, SteerResult::Unknown { .. }), "{steer:?}");
    let events = until(&mut handle, |e| matches!(e, EngineEvent::Exited { .. })).await;
    assert!(
        steer_updates(&events).is_empty(),
        "{:?}",
        steer_updates(&events)
    );
    handle.session.shutdown().await;
}

/// Final review finding 1 (v1 `ClaudeAdapterV2.ts:8918-8926`,
/// `ClaudeBackgroundWorkBlocksQueryReplacementError`): a settings change that needs a new process
/// is refused while a background subagent runs, and the subagent goes on to finish.
#[tokio::test]
async fn a_reopen_is_refused_while_a_background_subagent_runs() {
    let run = Run::new("wire/background_subagent_blocks_reopen.ndjson");
    let mut handle = run.start(MODEL, RuntimeMode::ApprovalRequired, None).await;
    turn(
        &handle,
        "Research in the background.",
        MODEL,
        RuntimeMode::ApprovalRequired,
    )
    .await;
    assert_eq!(
        finished(&until_finished(&mut handle).await),
        TurnOutcome::Done
    );
    let reopen = handle
        .session
        .start_turn(input("Next."), &settings(MODEL, RuntimeMode::FullAccess))
        .await;
    match &reopen {
        TurnStartResult::Declined { reason } => {
            assert!(reason.contains("background agents"), "{reason}")
        }
        other => panic!("a reopen ran over a background subagent: {other:?}"),
    }
    let later = until(&mut handle, |e| {
        matches!(e, EngineEvent::ItemCompleted { .. })
    })
    .await;
    let Some(EngineEvent::ItemCompleted { item, .. }) = later.last() else {
        unreachable!()
    };
    assert_eq!(item.status, TurnItemStatus::Completed);
    assert_eq!(run.starts().len(), 1, "no new Claude process");
    handle.session.shutdown().await;
    run.assert_replayed(1);
}

/// Final review finding 2: Claude answers the turn before its write is acknowledged; the start
/// still answers Accepted with the turn the TurnFinished names.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_result_before_the_start_ack_still_accepts_the_turn() {
    let run = Run::new("wire/result_before_start_ack.ndjson");
    let mut factory = run.factory();
    let (go_tx, go_rx) = std::sync::mpsc::channel::<()>();
    let go_rx = std::sync::Mutex::new(go_rx);
    factory.options.write_hook = Some(std::sync::Arc::new(move |line: &str| {
        if line.contains("Fast.") {
            let _ = go_rx
                .lock()
                .unwrap()
                .recv_timeout(std::time::Duration::from_secs(10));
        }
    }));
    let mut handle = goat2_engine_api::EngineFactory::start(
        &factory,
        run.spec(MODEL, RuntimeMode::FullAccess, None),
    )
    .await
    .unwrap();
    let EngineHandle {
        session, events, ..
    } = &mut handle;
    let full_access = settings(MODEL, RuntimeMode::FullAccess);
    let start = session.start_turn(input("Fast."), &full_access);
    let finished_turn = async {
        loop {
            let event = tokio::time::timeout(std::time::Duration::from_secs(10), events.recv())
                .await
                .expect("event within 10 s")
                .expect("events open");
            if let EngineEvent::TurnFinished { turn_id, .. } = event {
                go_tx.send(()).unwrap();
                return turn_id;
            }
        }
    };
    let (started, finished_id) = tokio::join!(start, finished_turn);
    assert_eq!(
        started,
        TurnStartResult::Accepted {
            turn_id: finished_id
        }
    );
    handle.session.shutdown().await;
    run.assert_replayed(1);
}

/// Final review finding 3: a CLI without `apply_flag_settings` cannot change effort, thinking or fast
/// mode on a live process, so `set_config` says so instead of reporting success, and does not ask again.
#[tokio::test]
async fn set_config_refuses_option_changes_it_cannot_apply() {
    use goat2_contracts::{ProviderOptionSelection, ProviderOptionSelectionValue as Choice};
    let run = Run::new("wire/set_config_options.ndjson");
    let handle = run.start(MODEL, RuntimeMode::FullAccess, None).await;
    let with = |id: &str, value: Choice| {
        let mut changed = settings(MODEL, RuntimeMode::FullAccess);
        changed.model_selection.options = Some(vec![ProviderOptionSelection {
            id: id.into(),
            value,
        }]);
        changed
    };
    let low = with("effort", Choice::Text("low".into()));
    handle
        .session
        .set_config(&low)
        .await
        .expect("a live change");
    handle
        .session
        .set_config(&low)
        .await
        .expect("nothing to change");
    let medium = with("effort", Choice::Text("medium".into()));
    for refused in [medium.clone(), medium] {
        let result = handle.session.set_config(&refused).await;
        assert!(
            matches!(result, Err(goat2_engine_api::EngineError::Unsupported(_))),
            "{result:?}"
        );
    }
    handle.session.shutdown().await;
    run.assert_replayed(1);
}

/// Final review 2 finding 1 (v1 `ClaudeAdapterV2.ts:7269-7315`, `:8749-8759`, `:8918-8926`;
/// `ClaudeBackgroundTasks.ts` local_bash roster): a background shell command blocks a reopen like
/// a background subagent, and once it finishes the reopen goes ahead.
#[tokio::test]
async fn a_background_command_blocks_a_reopen_until_it_finishes() {
    let run = Run::new("wire/background_command_blocks_reopen.ndjson");
    let mut factory = run.factory();
    let (seen_tx, mut seen_rx) = tokio::sync::mpsc::unbounded_channel::<()>();
    // The fake sends keep_alive right after the task_notification; once the hook sees it, the
    // notification has been applied.
    factory.options.frame_hook = Some(std::sync::Arc::new(move |_, line: &str| {
        if line.contains("keep_alive") {
            let _ = seen_tx.send(());
        }
    }));
    let mut handle = goat2_engine_api::EngineFactory::start(
        &factory,
        run.spec(MODEL, RuntimeMode::ApprovalRequired, None),
    )
    .await
    .unwrap();
    turn(
        &handle,
        "Start the server.",
        MODEL,
        RuntimeMode::ApprovalRequired,
    )
    .await;
    assert_eq!(
        finished(&until_finished(&mut handle).await),
        TurnOutcome::Done
    );
    let blocked = handle
        .session
        .start_turn(input("two"), &settings(MODEL, RuntimeMode::FullAccess))
        .await;
    match &blocked {
        TurnStartResult::Declined { reason } => {
            assert!(reason.contains("background agents or commands"), "{reason}")
        }
        other => panic!("a reopen ran over a background command: {other:?}"),
    }
    tokio::time::timeout(std::time::Duration::from_secs(10), seen_rx.recv())
        .await
        .expect("the command finished")
        .expect("hook alive");
    turn(&handle, "two", MODEL, RuntimeMode::FullAccess).await;
    let events = until_finished(&mut handle).await;
    assert_eq!(finished(&events), TurnOutcome::Done);
    assert_eq!(
        answers(&events, AssistantMessagePhase::FinalAnswer),
        vec!["two"]
    );
    assert_eq!(run.starts().len(), 2);
    handle.session.shutdown().await;
}

/// Final review 3 finding 1: a `set_config` that changes the model and switches to full access
/// is refused as a whole; no `set_model` reaches Claude before the refusal.
#[tokio::test]
async fn set_config_refuses_before_changing_anything() {
    let run = Run::new("wire/background_subagent_blocks_reopen.ndjson");
    let handle = run.start(MODEL, RuntimeMode::ApprovalRequired, None).await;
    let result = handle
        .session
        .set_config(&settings("claude-sonnet-5", RuntimeMode::FullAccess))
        .await;
    assert!(
        matches!(result, Err(goat2_engine_api::EngineError::Unsupported(_))),
        "{result:?}"
    );
    handle.session.shutdown().await;
    assert!(
        !run.stdin_frames()
            .iter()
            .any(|f| f["request"]["subtype"] == "set_model"),
        "set_model was sent before the refusal"
    );
}

/// Final review 4 finding 1: configuration changes are serialized with each other (and with turn
/// starts); a later `set_config` sees the earlier one's result instead of a stale mode.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_set_config_calls_apply_in_order() {
    let run = Run::new("wire/set_config_in_order.ndjson");
    let mut factory = run.factory();
    let (held_tx, mut held_rx) = tokio::sync::mpsc::unbounded_channel::<()>();
    let (go_tx, go_rx) = std::sync::mpsc::channel::<()>();
    let go_rx = std::sync::Mutex::new(go_rx);
    // Hold the response before it is applied: holding the stdin write acknowledgement does not
    // prevent the child from responding as soon as the request has been flushed.
    factory.options.frame_hook = Some(std::sync::Arc::new(move |_, line: &str| {
        if line.contains("control_response") && line.contains("acceptEdits") {
            let _ = held_tx.send(());
            let _ = go_rx
                .lock()
                .unwrap()
                .recv_timeout(std::time::Duration::from_secs(10));
        }
    }));
    let handle = goat2_engine_api::EngineFactory::start(
        &factory,
        run.spec(MODEL, RuntimeMode::ApprovalRequired, None),
    )
    .await
    .unwrap();
    let accept_edits = settings(MODEL, RuntimeMode::AutoAcceptEdits);
    let approval = settings(MODEL, RuntimeMode::ApprovalRequired);
    let first = handle.session.set_config(&accept_edits);
    let second = handle.session.set_config(&approval);
    tokio::pin!(first, second);
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        tokio::select! {
            result = &mut first => panic!("the first change finished while held: {result:?}"),
            held = held_rx.recv() => held.expect("the response hook closed before holding the response"),
        }
    })
    .await
    .expect("the first response was not held");
    // The second change must wait for the first instead of acting on the old mode.
    let early = tokio::time::timeout(std::time::Duration::from_millis(300), &mut second).await;
    assert!(
        early.is_err(),
        "the second change ran beside the first: {early:?}"
    );
    go_tx.send(()).unwrap();
    let (a, b) = tokio::join!(first, second);
    a.unwrap();
    b.unwrap();
    handle.session.shutdown().await;
    let modes: Vec<String> = run
        .stdin_frames()
        .iter()
        .filter(|f| f["request"]["subtype"] == "set_permission_mode")
        .filter_map(|f| f["request"]["mode"].as_str().map(str::to_owned))
        .collect();
    assert_eq!(modes, vec!["acceptEdits", "default"]);
    run.assert_replayed(1);
}

/// Final review 4 finding 2: Claude exiting while the GOAT MCP server is being registered fails
/// the start; it is not reported as a working session.
#[tokio::test]
async fn an_exit_during_mcp_registration_fails_the_start() {
    let run = Run::new("wire/exit_during_mcp_registration.ndjson");
    let started = goat2_engine_api::EngineFactory::start(
        &run.factory(),
        run.spec(MODEL, RuntimeMode::ApprovalRequired, None),
    )
    .await;
    match started {
        Err(goat2_engine_api::EngineError::StartFailed(reason)) => {
            assert!(reason.contains("MCP"), "{reason}");
            assert!(!reason.contains(MCP_TOKEN), "{reason}");
        }
        Err(other) => panic!("{other:?}"),
        Ok(_) => panic!("a session whose Claude exited during MCP registration started"),
    }
}

/// Final review 4 finding 2 (v1 `ClaudeAgentSdkQueryRunner.ts:609-625`): MCP servers Claude could
/// not attach are logged by name only (errors can echo headers), and the session carries on.
#[tokio::test]
async fn mcp_registration_errors_are_logged_by_server_name_only() {
    #[derive(Clone, Default)]
    struct Capture(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);
    impl std::io::Write for Capture {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let capture = Capture::default();
    let writer = capture.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(move || writer.clone())
        .with_ansi(false)
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);
    let run = Run::new("wire/mcp_registration_errors.ndjson");
    let handle = run.start(MODEL, RuntimeMode::ApprovalRequired, None).await;
    let logged = String::from_utf8(capture.0.lock().unwrap().clone()).unwrap();
    assert!(
        logged.contains("claude-mcp-servers-unavailable"),
        "{logged}"
    );
    assert!(logged.contains("goat"), "{logged}");
    assert!(
        !logged.contains(MCP_TOKEN) && !logged.contains("Bearer"),
        "{logged}"
    );
    handle.session.shutdown().await;
}

/// Final review 5 finding 1: Claude's last stderr line goes into exit and failure reasons the host
/// stores; the MCP bearer token in it is redacted.
#[tokio::test]
async fn stderr_reasons_never_carry_the_mcp_token() {
    let run = Run::new("wire/crash_stderr_with_token.ndjson");
    let mut handle = run.start(MODEL, RuntimeMode::FullAccess, None).await;
    turn(&handle, "Work.", MODEL, RuntimeMode::FullAccess).await;
    let events = until(&mut handle, |e| matches!(e, EngineEvent::Exited { .. })).await;
    let reasons: Vec<String> = events
        .iter()
        .filter_map(|e| match e {
            EngineEvent::TurnFinished {
                outcome: TurnOutcome::Failed { reason },
                ..
            } => Some(reason.clone()),
            EngineEvent::Exited { reason } => Some(reason.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(reasons.len(), 2, "{events:?}");
    for reason in &reasons {
        assert!(!reason.contains(MCP_TOKEN), "token leaked: {reason}");
        assert!(
            reason.contains("MCP error -32001"),
            "diagnostic kept: {reason}"
        );
    }
    handle.session.shutdown().await;
}

/// Final review 5 finding 3: when the permission-mode step of a `set_config` fails after the
/// model changed, the model is set back, so a failed change leaves the session as it was.
#[tokio::test]
async fn a_failed_set_config_rolls_the_model_back() {
    let run = Run::new("wire/set_config_rollback.ndjson");
    let handle = run.start(MODEL, RuntimeMode::ApprovalRequired, None).await;
    let result = handle
        .session
        .set_config(&settings("claude-sonnet-5", RuntimeMode::AutoAcceptEdits))
        .await;
    assert!(result.is_err(), "{result:?}");
    handle.session.shutdown().await;
    let models: Vec<String> = run
        .stdin_frames()
        .iter()
        .filter(|f| f["request"]["subtype"] == "set_model")
        .filter_map(|f| f["request"]["model"].as_str().map(str::to_owned))
        .collect();
    assert_eq!(
        models,
        vec!["claude-sonnet-5".to_string(), MODEL.to_string()]
    );
    run.assert_replayed(1);
}

/// Final review 6 finding 1: a result's error text goes into the failure reason the host stores;
/// the MCP token in it is redacted.
#[tokio::test]
async fn result_error_reasons_never_carry_the_mcp_token() {
    let run = Run::new("wire/result_error_with_token.ndjson");
    let mut handle = run.start(MODEL, RuntimeMode::FullAccess, None).await;
    turn(&handle, "Work.", MODEL, RuntimeMode::FullAccess).await;
    let events = until_finished(&mut handle).await;
    let TurnOutcome::Failed { reason } = finished(&events) else {
        panic!("not failed: {events:?}")
    };
    assert!(!reason.contains(MCP_TOKEN), "token leaked: {reason}");
    assert!(
        reason.contains("MCP error -32001"),
        "diagnostic kept: {reason}"
    );
    handle.session.shutdown().await;
}

/// Final review 6 finding 1: a control error Claude returns is redacted before `set_config`
/// hands it on.
#[tokio::test]
async fn control_errors_never_carry_the_mcp_token() {
    let run = Run::new("wire/control_error_with_token.ndjson");
    let handle = run.start(MODEL, RuntimeMode::ApprovalRequired, None).await;
    let result = handle
        .session
        .set_config(&settings(MODEL, RuntimeMode::AutoAcceptEdits))
        .await;
    let Err(error) = result else {
        panic!("refused change reported success")
    };
    let text = error.to_string();
    assert!(!text.contains(MCP_TOKEN), "token leaked: {text}");
    assert!(text.contains("refused"), "{text}");
    handle.session.shutdown().await;
}

/// Final review 6 finding 2: Claude never confirms a permission change, so whether it took
/// effect is unknown; the session ends (the host resumes it in a known state) instead of running
/// later turns under a mode the driver cannot vouch for.
#[tokio::test]
async fn an_unconfirmed_settings_change_ends_the_session() {
    let run = Run::new("wire/set_config_unconfirmed.ndjson");
    let mut factory = run.factory();
    factory.options.control_timeout = std::time::Duration::from_millis(300);
    let mut handle = goat2_engine_api::EngineFactory::start(
        &factory,
        run.spec(MODEL, RuntimeMode::ApprovalRequired, None),
    )
    .await
    .unwrap();
    let result = handle
        .session
        .set_config(&settings(MODEL, RuntimeMode::AutoAcceptEdits))
        .await;
    assert!(result.is_err(), "{result:?}");
    match next(&mut handle).await {
        EngineEvent::Exited { reason } => {
            assert!(reason.contains("did not confirm"), "{reason}")
        }
        other => panic!("the session went on after an unconfirmed change: {other:?}"),
    }
    handle.session.shutdown().await;
}

/// Final review 7 finding 2: only the servers GOAT registered are named in the warning; a key
/// Claude adds (which could hold a header) is counted, never printed.
#[tokio::test]
async fn mcp_error_keys_outside_the_request_are_never_logged() {
    #[derive(Clone, Default)]
    struct Capture(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);
    impl std::io::Write for Capture {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let capture = Capture::default();
    let writer = capture.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(move || writer.clone())
        .with_ansi(false)
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);
    let run = Run::new("wire/mcp_errors_odd_keys.ndjson");
    let handle = run.start(MODEL, RuntimeMode::ApprovalRequired, None).await;
    let logged = String::from_utf8(capture.0.lock().unwrap().clone()).unwrap();
    assert!(
        logged.contains("claude-mcp-servers-unavailable"),
        "{logged}"
    );
    assert!(logged.contains("goat"), "{logged}");
    assert!(
        !logged.contains(MCP_TOKEN) && !logged.contains("Bearer"),
        "{logged}"
    );
    handle.session.shutdown().await;
}

/// Final review 8 finding 1 (v1 `ClaudeAdapterV2.test.ts:12230-12253`): a subagent Claude reports
/// with task_started before the root result, without a launch acknowledgement, is live work; it
/// blocks a reopen until its notification.
#[tokio::test]
async fn a_started_subagent_task_blocks_a_reopen_until_it_finishes() {
    let run = Run::new("wire/subagent_task_started_blocks_reopen.ndjson");
    let mut factory = run.factory();
    let (seen_tx, mut seen_rx) = tokio::sync::mpsc::unbounded_channel::<()>();
    factory.options.frame_hook = Some(std::sync::Arc::new(move |_, line: &str| {
        if line.contains("keep_alive") {
            let _ = seen_tx.send(());
        }
    }));
    let mut handle = goat2_engine_api::EngineFactory::start(
        &factory,
        run.spec(MODEL, RuntimeMode::ApprovalRequired, None),
    )
    .await
    .unwrap();
    turn(
        &handle,
        "Spawn a background subagent and stop.",
        MODEL,
        RuntimeMode::ApprovalRequired,
    )
    .await;
    assert_eq!(
        finished(&until_finished(&mut handle).await),
        TurnOutcome::Done
    );
    let blocked = handle
        .session
        .start_turn(input("two"), &settings(MODEL, RuntimeMode::FullAccess))
        .await;
    match &blocked {
        TurnStartResult::Declined { reason } => {
            assert!(reason.contains("background agents"), "{reason}")
        }
        other => panic!("a reopen ran over a live subagent: {other:?}"),
    }
    tokio::time::timeout(std::time::Duration::from_secs(10), seen_rx.recv())
        .await
        .expect("the subagent finished")
        .expect("hook alive");
    turn(&handle, "two", MODEL, RuntimeMode::FullAccess).await;
    let events = until_finished(&mut handle).await;
    assert_eq!(finished(&events), TurnOutcome::Done);
    assert_eq!(run.starts().len(), 2);
    handle.session.shutdown().await;
}

/// Owner decision 2026-11-29 (deliberate difference from v1, which steers blindly): a CLI without
/// `command_lifecycle` cannot say whether it read a steer, so a steer is Declined and never
/// written; the host queues it as the next turn's followup with the same inputId, so it is
/// neither lost nor repeated.
#[tokio::test]
async fn a_steer_on_a_cli_without_lifecycle_is_declined_and_not_sent() {
    let run = Run::new("wire/no_lifecycle_steer_unread.ndjson");
    let mut handle = run.start(MODEL, RuntimeMode::FullAccess, None).await;
    let turn_id = turn(&handle, "Work.", MODEL, RuntimeMode::FullAccess).await;
    // system:init arrives first: the driver knows this CLI sends no lifecycle frames.
    tokio::time::sleep(std::time::Duration::from_millis(150)).await;
    let steer = handle
        .session
        .steer(&turn_id, input_as("steer-a", "Also this."))
        .await;
    assert!(matches!(steer, SteerResult::Declined { .. }), "{steer:?}");
    let events = until_finished(&mut handle).await;
    assert_eq!(finished(&events), TurnOutcome::Done);
    assert!(
        steer_updates(&events).is_empty(),
        "{:?}",
        steer_updates(&events)
    );
    handle.session.shutdown().await;
    assert!(
        !run.stdin_frames().iter().any(|f| f["priority"] == "next"),
        "the declined steer reached Claude"
    );
    run.assert_replayed(1);
}

/// Final review 9 finding 2: a subagent whose notification arrives before its task_started is
/// finished; the late start does not make it block a reopen.
#[tokio::test]
async fn a_subagent_finished_before_its_start_does_not_block_a_reopen() {
    let run = Run::new("wire/subagent_finished_before_started.ndjson");
    let mut handle = run.start(MODEL, RuntimeMode::ApprovalRequired, None).await;
    turn(
        &handle,
        "Spawn and stop.",
        MODEL,
        RuntimeMode::ApprovalRequired,
    )
    .await;
    assert_eq!(
        finished(&until_finished(&mut handle).await),
        TurnOutcome::Done
    );
    turn(&handle, "two", MODEL, RuntimeMode::FullAccess).await;
    let events = until_finished(&mut handle).await;
    assert_eq!(finished(&events), TurnOutcome::Done);
    assert_eq!(run.starts().len(), 2);
    handle.session.shutdown().await;
}

/// Context usage follows the current root request (v1 emitContextUsage): a placeholder without
/// input is skipped, message_delta completes message_start, a snapshot of a measured message adds
/// nothing, a subagent's message is ignored, a compaction resets to its post size, and the result
/// carries Claude's total_cost_usd, all before TurnFinished.
#[tokio::test]
async fn token_usage_follows_the_current_request() {
    let run = Run::new("wire/token_usage.ndjson");
    let home = run.dir.join("claude-home");
    std::fs::create_dir_all(&home).unwrap();
    let mut spec = run.spec(MODEL, RuntimeMode::ApprovalRequired, None);
    let env = &mut spec.instance.as_mut().unwrap().launch.as_mut().unwrap().env;
    env.insert("CLAUDE_CONFIG_DIR".into(), home.display().to_string());
    env.insert("CLAUDE_CODE_AUTO_COMPACT_WINDOW".into(), "400000".into());
    env.insert("DISABLE_COMPACT".into(), "0".into());
    env.insert("DISABLE_AUTO_COMPACT".into(), "0".into());
    let mut handle = goat2_engine_api::EngineFactory::start(&run.factory(), spec)
        .await
        .expect("start");
    let turn_id = turn(
        &handle,
        "Count the files.",
        MODEL,
        RuntimeMode::ApprovalRequired,
    )
    .await;
    let events = until_finished(&mut handle).await;
    assert!(matches!(finished(&events), TurnOutcome::Done));
    let usages: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            EngineEvent::TokenUsage { turn_id: t, usage } => {
                assert_eq!(t.as_deref(), Some(turn_id.as_str()));
                Some(usage.clone())
            }
            _ => None,
        })
        .collect();
    let used: Vec<u64> = usages.iter().map(|u| u.used_tokens).collect();
    assert_eq!(used, vec![2050, 900, 3501, 3501], "{usages:?}");
    for usage in &usages {
        assert_eq!(usage.max_tokens, Some(1_000_000));
        assert_eq!(usage.auto_compact_threshold, Some(367_000));
    }
    let first = &usages[0];
    assert_eq!(first.input_tokens, Some(2000));
    assert_eq!(first.cached_input_tokens, Some(800));
    assert_eq!(first.output_tokens, Some(50));
    assert_eq!(first.last_used_tokens, Some(2050));
    assert_eq!(first.last_input_tokens, Some(2000));
    assert_eq!(first.cost, None);
    assert_eq!(
        usages[1].input_tokens, None,
        "a compaction reports its size only"
    );
    assert_eq!(usages[2].cost, None);
    let cost = usages[3].cost.as_ref().expect("result cost");
    assert_eq!(cost.currency, "USD");
    assert_eq!(cost.amount.as_f64(), Some(0.0123));
    let last_usage = events
        .iter()
        .rposition(|e| matches!(e, EngineEvent::TokenUsage { .. }))
        .unwrap();
    let finished_at = events
        .iter()
        .position(|e| matches!(e, EngineEvent::TurnFinished { .. }))
        .unwrap();
    assert!(last_usage < finished_at);
    handle.session.shutdown().await;
    run.assert_replayed(1);
}

/// Thinking streams live (v1 reasoningDeltas, ClaudeAdapterV2.ts:6793-6830): each thinking_delta
/// is a ContentDelta with ReasoningText on the reasoning item's id, before the snapshot completes
/// that item under the same id; answer text keeps TextDelta on its own id.
#[tokio::test]
async fn thinking_streams_as_reasoning_deltas_on_the_reasoning_item() {
    let run = Run::new("wire/thinking_stream.ndjson");
    let mut handle = run.start(MODEL, RuntimeMode::ApprovalRequired, None).await;
    let turn_id = turn(
        &handle,
        "Think, then answer.",
        MODEL,
        RuntimeMode::ApprovalRequired,
    )
    .await;
    let events = until_finished(&mut handle).await;
    assert_eq!(finished(&events), TurnOutcome::Done);
    let reasoning: Vec<(usize, String)> = events
        .iter()
        .enumerate()
        .filter_map(|(at, event)| match event {
            EngineEvent::ContentDelta {
                turn_id: t,
                item_id,
                stream_kind,
                text,
            } => {
                assert_eq!(t, &turn_id);
                assert_eq!(item_id.as_str(), "msg_t:0");
                assert_eq!(
                    *stream_kind,
                    goat2_contracts::ContentStreamKind::ReasoningText
                );
                Some((at, text.clone()))
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        reasoning
            .iter()
            .map(|(_, t)| t.as_str())
            .collect::<Vec<_>>(),
        vec!["The user wants ", "a short answer."]
    );
    let completed = events
        .iter()
        .position(|event| {
            matches!(event, EngineEvent::ItemCompleted { item, .. }
                if item.id.as_str() == "msg_t:0"
                    && matches!(&item.body, TurnItemBody::Reasoning { text, .. }
                        if text == "The user wants a short answer."))
        })
        .expect("the reasoning item completes under the streamed id");
    assert!(reasoning.iter().all(|(at, _)| *at < completed));
    let text_deltas: Vec<(String, String)> = events
        .iter()
        .filter_map(|event| match event {
            EngineEvent::TextDelta { item_id, text, .. } => {
                Some((item_id.as_str().to_string(), text.clone()))
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        text_deltas,
        vec![("msg_t:1".to_string(), "Done.".to_string())]
    );
    assert_eq!(
        answers(&events, AssistantMessagePhase::FinalAnswer),
        vec!["Done."]
    );
    handle.session.shutdown().await;
    run.assert_replayed(1);
}

/// A provider instance's home is Claude's CLAUDE_CONFIG_DIR (v1 makeClaudeEnvironment: a set home
/// beats an inherited one), and the sign-in message does not name it (home paths are never stored).
#[tokio::test]
async fn an_instance_home_is_the_claude_config_dir_and_stays_out_of_messages() {
    let run = Run::new("wire/auth_failure_2_1_332.ndjson");
    let home = run.dir.join("provider-homes-claudeAgent-work");
    std::fs::create_dir_all(&home).unwrap();
    let mut spec = run.spec("haiku", RuntimeMode::ApprovalRequired, None);
    let instance = spec.instance.as_mut().unwrap();
    instance.home = Some(home.clone());
    instance
        .launch
        .as_mut()
        .unwrap()
        .env
        .insert("CLAUDE_CONFIG_DIR".into(), "/inherited/claude".into());
    let mut handle = goat2_engine_api::EngineFactory::start(&run.factory(), spec)
        .await
        .expect("start");
    handle
        .session
        .start_turn(
            input("Say hi in three words."),
            &settings("haiku", RuntimeMode::ApprovalRequired),
        )
        .await;
    let events = until_finished(&mut handle).await;
    let TurnOutcome::Failed { reason } = finished(&events) else {
        panic!("not failed")
    };
    assert!(reason.contains("claude auth login"), "{reason}");
    let home_text = home.display().to_string();
    for event in &events {
        let printed = format!("{event:?}");
        assert!(!printed.contains(&home_text), "home path in {printed}");
    }
    handle.session.shutdown().await;
    run.assert_replayed(1);
    assert_eq!(
        run.starts()[0]["env"]["CLAUDE_CONFIG_DIR"],
        serde_json::json!(home_text)
    );
}

/// v1 (ClaudeAdapterV2.ts:8154-8168): Claude completes the turn's prompt without starting a
/// turn for it; the turn fails with v1's text instead of waiting for a result that never comes.
#[tokio::test]
async fn a_prompt_completed_without_starting_fails_the_turn() {
    let run = Run::new("wire/prompt_completed_without_start.ndjson");
    let mut handle = run.start(MODEL, RuntimeMode::ApprovalRequired, None).await;
    turn(&handle, "Hello.", MODEL, RuntimeMode::ApprovalRequired).await;
    let events = until_finished(&mut handle).await;
    assert_eq!(
        finished(&events),
        TurnOutcome::Failed {
            reason: "Claude acknowledged the message but never started a turn for it.".into()
        }
    );
    handle.session.shutdown().await;
}

/// A held wake counts as background work: a settings change that needs a new process is
/// declined with v1's text instead of killing the wake; the wake then runs as a continuation and
/// the next prompt runs normally.
#[tokio::test]
async fn a_held_wake_blocks_a_reopen() {
    let run = Run::new("wire/wake_blocks_reopen.ndjson");
    let mut handle = run.start(MODEL, RuntimeMode::ApprovalRequired, None).await;
    turn(
        &handle,
        "Start the work.",
        MODEL,
        RuntimeMode::ApprovalRequired,
    )
    .await;
    assert_eq!(
        finished(&until_finished(&mut handle).await),
        TurnOutcome::Done
    );
    let events = until(&mut handle, |e| {
        matches!(e, EngineEvent::ContinuationRequested { .. })
    })
    .await;
    let Some(EngineEvent::ContinuationRequested { key, .. }) = events.last().cloned() else {
        unreachable!()
    };
    let declined = handle
        .session
        .start_turn(input("Next."), &settings(MODEL, RuntimeMode::FullAccess))
        .await;
    match declined {
        TurnStartResult::Declined { reason } => {
            assert!(reason.contains("background"), "{reason}")
        }
        other => panic!("{other:?}"),
    }
    match handle
        .session
        .start_continuation(
            &key,
            input("continuation"),
            &settings(MODEL, RuntimeMode::ApprovalRequired),
        )
        .await
    {
        TurnStartResult::Accepted { .. } => {}
        other => panic!("{other:?}"),
    }
    let wake = until_finished(&mut handle).await;
    assert_eq!(
        answers(&wake, AssistantMessagePhase::FinalAnswer),
        vec!["WAKING"]
    );
    turn(&handle, "Next.", MODEL, RuntimeMode::ApprovalRequired).await;
    let next = until_finished(&mut handle).await;
    assert_eq!(
        answers(&next, AssistantMessagePhase::FinalAnswer),
        vec!["NEXT"]
    );
    handle.session.shutdown().await;
    run.assert_replayed(1);
}

/// Review P3 on 1dcf498: on a lifecycle CLI a result with no echo and no origin is the turn's own,
/// even while its prompt was only seen `queued` (no `started`): it ends the turn (v1 needs
/// positive evidence before calling a result a wake's).
#[tokio::test]
async fn a_result_without_evidence_ends_the_turn_even_before_started() {
    let run = Run::new("wire/result_without_evidence_while_queued.ndjson");
    let mut handle = run.start(MODEL, RuntimeMode::ApprovalRequired, None).await;
    turn(&handle, "Hello.", MODEL, RuntimeMode::ApprovalRequired).await;
    let events = until_finished(&mut handle).await;
    assert_eq!(finished(&events), TurnOutcome::Done);
    assert_eq!(
        answers(&events, AssistantMessagePhase::FinalAnswer),
        vec!["Hi."]
    );
    handle.session.shutdown().await;
    run.assert_replayed(1);
}

/// `TurnStarted` (engine-api, lane B 1918b91): a turn the host started for a run is announced
/// exactly once, with that run and the turn id, before any other event of the turn; a turn with no
/// run is never announced; the session says it reports turn starts.
#[tokio::test]
async fn a_turn_with_a_run_is_announced_before_its_events() {
    let run = Run::new("wire/thinking_stream.ndjson");
    let mut handle = run.start(MODEL, RuntimeMode::ApprovalRequired, None).await;
    assert!(handle.session.reports_turn_started());
    let mut with_run = settings(MODEL, RuntimeMode::ApprovalRequired);
    with_run.run_id = Some(goat2_contracts::RunId::from("run-1"));
    let turn_id = match handle
        .session
        .start_turn(input("Think, then answer."), &with_run)
        .await
    {
        TurnStartResult::Accepted { turn_id } => turn_id,
        other => panic!("{other:?}"),
    };
    let events = until_finished(&mut handle).await;
    let announced: Vec<usize> = events
        .iter()
        .enumerate()
        .filter_map(|(at, e)| match e {
            EngineEvent::TurnStarted { run_id, turn } => {
                assert_eq!(run_id.as_str(), "run-1");
                assert_eq!(turn.id, turn_id);
                assert_eq!(turn.driver, goat2_contracts::EngineDriver::ClaudeAgent);
                Some(at)
            }
            _ => None,
        })
        .collect();
    assert_eq!(announced.len(), 1, "{events:?}");
    let first_of_turn = events
        .iter()
        .position(|e| !matches!(e, EngineEvent::TurnStarted { .. }))
        .unwrap();
    assert!(announced[0] < first_of_turn, "{events:?}");
    assert!(
        events.len() > 3,
        "the turn has deltas, items and usage after the announcement"
    );
    handle.session.shutdown().await;
    run.assert_replayed(1);
}

#[tokio::test]
async fn a_turn_without_a_run_is_not_announced() {
    let run = Run::new("wire/thinking_stream.ndjson");
    let mut handle = run.start(MODEL, RuntimeMode::ApprovalRequired, None).await;
    turn(
        &handle,
        "Think, then answer.",
        MODEL,
        RuntimeMode::ApprovalRequired,
    )
    .await;
    let events = until_finished(&mut handle).await;
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, EngineEvent::TurnStarted { .. })),
        "{events:?}"
    );
    handle.session.shutdown().await;
    run.assert_replayed(1);
}

/// A continuation the host runs for a run (a held wake) is announced before its replayed frames.
#[tokio::test]
async fn a_continuation_with_a_run_is_announced_before_its_replay() {
    let run = Run::new("wire/wake_blocks_reopen.ndjson");
    let mut handle = run.start(MODEL, RuntimeMode::ApprovalRequired, None).await;
    turn(
        &handle,
        "Start the work.",
        MODEL,
        RuntimeMode::ApprovalRequired,
    )
    .await;
    assert_eq!(
        finished(&until_finished(&mut handle).await),
        TurnOutcome::Done
    );
    let events = until(&mut handle, |e| {
        matches!(e, EngineEvent::ContinuationRequested { .. })
    })
    .await;
    let Some(EngineEvent::ContinuationRequested { key, .. }) = events.last().cloned() else {
        unreachable!()
    };
    let mut with_run = settings(MODEL, RuntimeMode::ApprovalRequired);
    with_run.run_id = Some(goat2_contracts::RunId::from("run-wake"));
    let wake_turn = match handle
        .session
        .start_continuation(&key, input("continuation"), &with_run)
        .await
    {
        TurnStartResult::Accepted { turn_id } => turn_id,
        other => panic!("{other:?}"),
    };
    let wake = until_finished(&mut handle).await;
    match wake.first() {
        Some(EngineEvent::TurnStarted { run_id, turn }) => {
            assert_eq!(run_id.as_str(), "run-wake");
            assert_eq!(turn.id, wake_turn);
        }
        other => panic!("first event of the continuation: {other:?}"),
    }
    assert_eq!(
        wake.iter()
            .filter(|e| matches!(e, EngineEvent::TurnStarted { .. }))
            .count(),
        1
    );
    turn(&handle, "Next.", MODEL, RuntimeMode::ApprovalRequired).await;
    until_finished(&mut handle).await;
    handle.session.shutdown().await;
    run.assert_replayed(1);
}

/// Review P2-1 on 1aef2f9: a permission request handled before any frame of the turn (here,
/// while the prompt's write acknowledgement is held) still comes after the turn's TurnStarted.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_request_before_any_turn_frame_comes_after_the_announcement() {
    let run = Run::new("wire/request_before_turn_frames.ndjson");
    let mut factory = run.factory();
    let (go_tx, go_rx) = std::sync::mpsc::channel::<()>();
    let go_rx = std::sync::Mutex::new(go_rx);
    factory.options.write_hook = Some(std::sync::Arc::new(move |line: &str| {
        if line.contains("Ask first.") {
            let _ = go_rx
                .lock()
                .unwrap()
                .recv_timeout(std::time::Duration::from_secs(10));
        }
    }));
    let mut handle = goat2_engine_api::EngineFactory::start(
        &factory,
        run.spec(MODEL, RuntimeMode::ApprovalRequired, None),
    )
    .await
    .unwrap();
    let mut with_run = settings(MODEL, RuntimeMode::ApprovalRequired);
    with_run.run_id = Some(goat2_contracts::RunId::from("run-req"));
    let EngineHandle {
        session, events, ..
    } = &mut handle;
    let start = session.start_turn(input("Ask first."), &with_run);
    let collect = async {
        let mut seen = Vec::new();
        loop {
            let event = tokio::time::timeout(std::time::Duration::from_secs(10), events.recv())
                .await
                .expect("event within 10 s")
                .expect("events open");
            let opened = matches!(event, EngineEvent::RequestOpened { .. });
            seen.push(event);
            if opened {
                // Only now let the prompt's write be acknowledged.
                let _ = go_tx.send(());
                return seen;
            }
        }
    };
    let (started, seen) = tokio::join!(start, collect);
    assert!(
        matches!(started, TurnStartResult::Accepted { .. }),
        "{started:?}"
    );
    let announced = seen
        .iter()
        .position(|e| matches!(e, EngineEvent::TurnStarted { .. }))
        .expect("the turn is announced");
    let opened = seen
        .iter()
        .position(|e| matches!(e, EngineEvent::RequestOpened { .. }))
        .unwrap();
    assert!(announced < opened, "{seen:?}");
    handle.session.shutdown().await;
}

/// A tool still running when the turn is interrupted ends interrupted before TurnFinished
/// (v1 endToolCalls), so no running row outlives its turn.
#[tokio::test]
async fn a_running_tool_ends_with_its_interrupted_turn() {
    let run = Run::new("wire/interrupt_pending_approval.ndjson");
    let mut factory = run.factory();
    factory.options.interrupt_settle_timeout = std::time::Duration::from_secs(30);
    let mut handle = goat2_engine_api::EngineFactory::start(
        &factory,
        run.spec(MODEL, RuntimeMode::ApprovalRequired, None),
    )
    .await
    .unwrap();
    let turn_id = turn(
        &handle,
        "Run the tests.",
        MODEL,
        RuntimeMode::ApprovalRequired,
    )
    .await;
    let opened = until(&mut handle, |e| {
        matches!(e, EngineEvent::RequestOpened { .. })
    })
    .await;
    let running = opened
        .iter()
        .find_map(|e| match e {
            EngineEvent::ItemStarted { item, .. } => Some(item.clone()),
            _ => None,
        })
        .expect("the Bash call shows running");
    assert_eq!(running.id.as_str(), "toolu_bash1");
    assert_eq!(running.status, TurnItemStatus::Running);
    match &running.body {
        TurnItemBody::CommandExecution { input, output, .. } => {
            assert!(input.contains("npm test"), "{input}");
            assert!(output.is_none(), "no output while running");
        }
        other => panic!("{other:?}"),
    }
    handle.session.interrupt(&turn_id).await.unwrap();
    let events = until_finished(&mut handle).await;
    let ended = events
        .iter()
        .position(|e| matches!(e, EngineEvent::ItemCompleted { item, .. } if item.id == running.id))
        .expect("the running row ends");
    let EngineEvent::ItemCompleted { item, .. } = &events[ended] else {
        unreachable!()
    };
    assert_eq!(item.status, TurnItemStatus::Interrupted);
    assert_eq!(item.ordinal, running.ordinal);
    let finished_at = events
        .iter()
        .position(|e| matches!(e, EngineEvent::TurnFinished { .. }))
        .unwrap();
    assert!(ended < finished_at, "ended before TurnFinished");
    assert_eq!(finished(&events), TurnOutcome::Interrupted);
    handle.session.shutdown().await;
}

/// A goat_call to GOAT's server keeps only its target, and a finished dynamic tool keeps the
/// compact metadata of its output (v1 compactDynamicToolOutput), so an html.render row survives
/// (P3-R). The running row has the target and no metadata; a target or metadata the secret rules
/// would change is dropped; a refused call (spellings disagree) keeps no target.
#[tokio::test]
async fn goat_call_keeps_its_target_and_the_page_it_rendered() {
    let run = Run::new("wire/goat_call_html_render.ndjson");
    let mut handle = run.start(MODEL, RuntimeMode::FullAccess, None).await;
    turn(&handle, "Show a chart.", MODEL, RuntimeMode::FullAccess).await;
    let events = until_finished(&mut handle).await;
    assert_eq!(finished(&events), TurnOutcome::Done);
    let dynamic = |item: &goat2_contracts::TurnItem| match &item.body {
        TurnItemBody::DynamicTool {
            input, output_meta, ..
        } => (input.clone(), output_meta.clone()),
        other => panic!("{other:?}"),
    };
    let started = |id: &str| {
        events
            .iter()
            .find_map(|e| match e {
                EngineEvent::ItemStarted { item, .. } if item.id.as_str() == id => {
                    Some(dynamic(item))
                }
                _ => None,
            })
            .expect("running row")
    };
    let completed = |id: &str| {
        events
            .iter()
            .find_map(|e| match e {
                EngineEvent::ItemCompleted { item, .. } if item.id.as_str() == id => {
                    Some(dynamic(item))
                }
                _ => None,
            })
            .expect("finished row")
    };
    // html.render: target only (no args), and the page it rendered.
    let (input, meta) = started("toolu_g1");
    assert_eq!(input, json!({"path": "html.render"}));
    assert!(meta.is_none(), "a running row has no metadata");
    let (input, meta) = completed("toolu_g1");
    assert_eq!(input, json!({"path": "html.render"}));
    let meta = serde_json::to_value(meta.expect("metadata")).unwrap();
    assert_eq!(
        meta["htmlRender"],
        json!({"attachmentId": "att-1", "title": "Sales", "height": 320})
    );
    assert!(!meta.to_string().contains("Private body"), "{meta}");
    // A target and metadata carrying the GOAT bearer are dropped.
    let (input, meta) = completed("toolu_g2");
    assert_eq!(input, Value::Null);
    assert!(meta.is_none(), "{meta:?}");
    assert_eq!(started("toolu_g2").0, Value::Null);
    // Spellings that disagree: the server refused it, no target; its metadata stays.
    let (input, meta) = completed("toolu_g3");
    assert_eq!(input, Value::Null);
    assert_eq!(
        serde_json::to_value(meta.expect("metadata")).unwrap()["threadId"],
        json!("thread-9")
    );
    let all = format!("{events:?}");
    assert!(!all.contains(MCP_TOKEN), "token in an event");
    assert!(!all.contains("secret body"), "goat_call args kept");
    // The tool's final output stays on the finished item for the store's blob (owner
    // 2026-12-01), redacted: the GOAT bearer in toolu_g2's result never leaves the driver.
    let output = |id: &str| {
        events
            .iter()
            .find_map(|e| match e {
                EngineEvent::ItemCompleted { item, .. } if item.id.as_str() == id => {
                    match &item.body {
                        TurnItemBody::DynamicTool {
                            output,
                            output_omitted,
                            ..
                        } => Some((output.clone(), *output_omitted)),
                        _ => None,
                    }
                }
                _ => None,
            })
            .expect("finished row")
    };
    let (kept, omitted) = output("toolu_g1");
    let kept = kept.expect("output kept");
    assert_eq!(kept[0]["type"], "text");
    assert!(kept.to_string().contains("Private body"), "{kept}");
    assert_eq!(omitted, None);
    let (scrubbed, _) = output("toolu_g2");
    assert!(
        scrubbed
            .expect("output kept")
            .to_string()
            .contains("[redacted]")
    );
    handle.session.shutdown().await;
}

/// Lane C's load flake: shutdown closes stdin and waits the kill grace for the fake to log "done"
/// and exit. A fake slow to get there (a loaded machine) must still be counted, not killed first.
#[tokio::test]
async fn a_fake_slow_to_finish_after_shutdown_is_still_replayed() {
    let run = Run::new("wire/exit_plan_mode.ndjson");
    let mut factory = run.factory();
    factory
        .options
        .launch
        .env
        .push(("GOAT2_FAKE_CLAUDE_DONE_DELAY_MS".into(), "3000".into()));
    let mut handle = goat2_engine_api::EngineFactory::start(
        &factory,
        run.spec(MODEL, RuntimeMode::ApprovalRequired, None),
    )
    .await
    .unwrap();
    turn(
        &handle,
        "Plan the fix.",
        MODEL,
        RuntimeMode::ApprovalRequired,
    )
    .await;
    let events = until_finished(&mut handle).await;
    assert_eq!(finished(&events), TurnOutcome::Done);
    handle.session.shutdown().await;
    run.assert_replayed(1);
}

/// GOAT 1's computer-use MCP server is `cua-driver` (mcpSession.ts:86), so its tools are
/// `mcp__cua-driver__*` (ClaudeAdapterV2.ts:747). With no driver attached the request is denied
/// with v1's text (ClaudeAdapterV2.ts:8261-8272), never shown as an approval card.
#[tokio::test]
async fn a_cua_driver_tool_is_denied_without_an_approval_card() {
    let run = Run::new("wire/cua_driver_denied.ndjson");
    let mut handle = run.start(MODEL, RuntimeMode::ApprovalRequired, None).await;
    turn(
        &handle,
        "Take a screenshot.",
        MODEL,
        RuntimeMode::ApprovalRequired,
    )
    .await;
    let events = until_finished(&mut handle).await;
    assert_eq!(finished(&events), TurnOutcome::Done);
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, EngineEvent::RequestOpened { .. })),
        "no approval card for a cua-driver tool"
    );
    handle.session.shutdown().await;
    run.assert_replayed(1);
}

/// The session's native subagent limit reaches the launch (v1 ClaudeAdapterV2.ts:8790-8803,
/// 8970-8974, 8994): a cap on a CLI that reads it, Agent removed on an older one and for a bot (0).
#[tokio::test]
async fn the_subagent_limit_caps_or_removes_agent_at_launch() {
    async fn launched(limit: Option<u32>, version: Option<&str>) -> Value {
        let run = Run::new("wire/result_before_start_ack.ndjson");
        let mut factory = run.factory();
        if let Some(version) = version {
            factory
                .options
                .launch
                .env
                .push(("GOAT2_FAKE_CLAUDE_VERSION".into(), version.into()));
        }
        let mut spec = run.spec(MODEL, RuntimeMode::FullAccess, None);
        spec.native_subagent_limit = limit;
        let handle = goat2_engine_api::EngineFactory::start(&factory, spec)
            .await
            .expect("start");
        handle.session.shutdown().await;
        run.starts().into_iter().next().expect("one launch")
    }
    let disallowed = |start: &Value| {
        let args: Vec<&str> = start["args"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .collect();
        args.windows(2)
            .any(|w| w[0] == "--disallowedTools" && w[1] == "Agent,Task")
    };
    let capped = launched(Some(3), None).await;
    assert_eq!(capped["env"]["CLAUDE_CODE_MAX_CONCURRENT_SUBAGENTS"], "3");
    assert!(!disallowed(&capped));
    let old_cli = launched(Some(3), Some("2.1.216")).await;
    assert!(old_cli["env"]["CLAUDE_CODE_MAX_CONCURRENT_SUBAGENTS"].is_null());
    assert!(disallowed(&old_cli));
    let bot = launched(Some(0), None).await;
    assert!(disallowed(&bot));
    let default = launched(None, None).await;
    assert!(!disallowed(&default));
    assert!(default["env"]["CLAUDE_CODE_MAX_CONCURRENT_SUBAGENTS"].is_null());
}

#[tokio::test]
async fn additional_workspace_roots_reach_the_claude_process() {
    let run = Run::new("wire/ask_user_question.ndjson");
    let mut spec = run.spec(MODEL, RuntimeMode::ApprovalRequired, None);
    let folders = [run.dir.join("shared tools"), run.dir.join("docs")];
    for folder in &folders {
        std::fs::create_dir(folder).unwrap();
    }
    spec.engine.additional_workspace_roots =
        Some(folders.iter().map(|p| p.display().to_string()).collect());
    let handle = goat2_engine_api::EngineFactory::start(&run.factory(), spec)
        .await
        .unwrap();
    handle.session.shutdown().await;
    let args: Vec<String> = serde_json::from_value(run.starts()[0]["args"].clone()).unwrap();
    for folder in folders {
        assert!(
            args.windows(2)
                .any(|pair| pair[0] == "--add-dir" && pair[1] == folder.to_string_lossy())
        );
    }
}

/// v1 passes the thread's attachments folder after the cwd (ClaudeAdapterV2.ts:737-743), so
/// Claude can read attached files outside the workspace.
#[tokio::test]
async fn the_attachments_folder_is_an_added_directory_after_the_cwd() {
    let run = Run::new("wire/result_before_start_ack.ndjson");
    let blobs = run.dir.join("thread-blobs");
    std::fs::create_dir_all(&blobs).unwrap();
    let mut factory = run.factory();
    let dir = blobs.clone();
    factory.options.attachments_dir = Some(std::sync::Arc::new(move |_| Some(dir.clone())));
    let spec = run.spec(MODEL, RuntimeMode::FullAccess, None);
    let cwd = spec.engine.cwd.clone();
    let handle = goat2_engine_api::EngineFactory::start(&factory, spec)
        .await
        .expect("start");
    handle.session.shutdown().await;
    let start = run.starts().into_iter().next().expect("one launch");
    let args: Vec<&str> = start["args"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    let dirs: Vec<&str> = args
        .windows(2)
        .filter(|w| w[0] == "--add-dir")
        .map(|w| w[1])
        .collect();
    assert_eq!(
        dirs,
        vec![cwd.as_str(), blobs.to_str().unwrap()],
        "{args:?}"
    );
    // Readable, never editable: it also holds the host's stored tool outputs (review P2).
    let settings: Value = args
        .windows(2)
        .find(|w| w[0] == "--settings")
        .map(|w| serde_json::from_str(w[1]).unwrap())
        .expect("--settings");
    let rooted = format!("/{}", blobs.to_str().unwrap());
    assert_eq!(
        settings["permissions"]["deny"],
        json!([format!("Edit({rooted}/**)"), format!("Write({rooted}/**)")])
    );
}

/// Wire proof for GOAT MCP read-only vs approval boundary in `ApprovalRequired` mode:
/// - `mcp__goat__goat_call` with `thread.read` is auto-allowed without opening an approval card.
/// - `mcp__goat__goat_call` with `worktree.remove` opens `RequestKind::Approval` and waits for
///   the user's decision.
/// - `mcp__goat__goat_screen_run` opens `RequestKind::Approval` (with screen code redacted) and
///   denies on the wire when declined.
#[tokio::test]
async fn goat_mcp_read_only_auto_allows_while_write_and_screen_require_approval() {
    let run = Run::new("wire/goat_mcp_approval_boundary.ndjson");
    let mut handle = run.start(MODEL, RuntimeMode::ApprovalRequired, None).await;
    turn(
        &handle,
        "Read thread, remove worktree, and run screen.",
        MODEL,
        RuntimeMode::ApprovalRequired,
    )
    .await;

    // First approval opened must be `worktree.remove` (`thread.read` was auto-allowed).
    let first_events = until(&mut handle, |e| {
        matches!(e, EngineEvent::RequestOpened { .. })
    })
    .await;
    let Some(EngineEvent::RequestOpened {
        key: write_key,
        kind: write_kind,
        summary: write_summary,
        item_id: write_item_id,
        ..
    }) = first_events.last().cloned()
    else {
        unreachable!()
    };
    assert_eq!(write_kind, RequestKind::Approval);
    assert_eq!(
        write_item_id.as_ref().map(|id| id.as_str()),
        Some("toolu_write1")
    );
    assert_eq!(write_summary, "mcp__goat__goat_call: worktree.remove");
    handle
        .session
        .answer_request(
            &write_key,
            RequestAnswer {
                outcome: RequestOutcome::Accept,
                text: None,
                answers: None,
            },
        )
        .await
        .unwrap();

    // Second approval opened must be `goat_screen_run`, with screen code redacted.
    let second_events = until(&mut handle, |e| {
        matches!(e, EngineEvent::RequestOpened { .. })
    })
    .await;
    let Some(EngineEvent::RequestOpened {
        key: screen_key,
        kind: screen_kind,
        summary: screen_summary,
        item_id: screen_item_id,
        ..
    }) = second_events.last().cloned()
    else {
        unreachable!()
    };
    assert_eq!(screen_kind, RequestKind::Approval);
    assert_eq!(
        screen_item_id.as_ref().map(|id| id.as_str()),
        Some("toolu_screen1")
    );
    assert_eq!(screen_summary, "Screen tool");
    assert!(!screen_summary.contains("const secret"));
    handle
        .session
        .answer_request(
            &screen_key,
            RequestAnswer {
                outcome: RequestOutcome::Decline,
                text: None,
                answers: None,
            },
        )
        .await
        .unwrap();

    let rest = until_finished(&mut handle).await;
    assert_eq!(finished(&rest), TurnOutcome::Done);
    handle.session.shutdown().await;
    run.assert_replayed(1);

    // Launch argv must pre-approve only `mcp__goat__goat_describe`, never `mcp__goat__*`.
    let start = &run.starts()[0];
    let args: Vec<String> = serde_json::from_value(start["args"].clone()).unwrap();
    let allowed_at = args
        .iter()
        .position(|a| a == "--allowedTools")
        .expect("--allowedTools");
    assert_eq!(args[allowed_at + 1], "mcp__goat__goat_describe");
    assert!(!args.iter().any(|a| a == "mcp__goat__*"));
}

#[tokio::test]
async fn capped_session_reuses_version_until_binary_mtime_changes() {
    use goat2_engine_api::EngineFactory;
    let run = Run::new("wire/result_before_start_ack.ndjson");
    let mut factory = run.factory();
    let binary = run
        .dir
        .join(if cfg!(windows) { "probe.exe" } else { "probe" });
    std::fs::copy(&factory.options.launch.binary, &binary).unwrap();
    factory.options.launch.binary = binary.clone();
    let count = run.dir.join("version-calls");
    factory.options.launch.env.push((
        "GOAT2_FAKE_VERSION_COUNT".into(),
        count.display().to_string(),
    ));
    let original = binary.metadata().unwrap().modified().unwrap();
    for (i, expected) in [1, 1, 2].into_iter().enumerate() {
        if i == 2 {
            std::fs::File::options()
                .write(true)
                .open(&binary)
                .unwrap()
                .set_modified(original - std::time::Duration::from_secs(120))
                .unwrap();
        }
        let mut spec = run.spec(MODEL, RuntimeMode::FullAccess, None);
        spec.thread_id = goat2_contracts::ThreadId::new(format!("thread-{i}"));
        spec.native_subagent_limit = Some(3);
        let handle = factory.start(spec).await.unwrap();
        handle.session.shutdown().await;
        assert_eq!(
            std::fs::read(&count).unwrap().len(),
            expected,
            "session {i}"
        );
    }
}

#[cfg(unix)]
#[tokio::test]
async fn unchanged_wrapper_cannot_hide_a_downgrade_from_a_capped_session() {
    use goat2_engine_api::EngineFactory;
    use std::os::unix::fs::PermissionsExt;
    let run = Run::new("wire/result_before_start_ack.ndjson");
    let mut factory = run.factory();
    let wrapper = run.dir.join("launcher");
    let downstream = run.dir.join("downstream");
    std::fs::write(&wrapper, "#!/bin/sh\nexec \"$VERSION_TARGET\" \"$@\"\n").unwrap();
    std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();
    factory.options.launch.env.extend([
        ("VERSION_TARGET".into(), downstream.display().to_string()),
        (
            "SESSION_BINARY".into(),
            factory.options.launch.binary.display().to_string(),
        ),
    ]);
    factory.options.launch.binary = wrapper;
    for version in ["2.1.217", "2.1.216"] {
        std::fs::write(&downstream, format!("#!/bin/sh\nif [ \"$1\" = --version ]; then echo {version}; exit; fi\nexec \"$SESSION_BINARY\" \"$@\"\n")).unwrap();
        std::fs::set_permissions(&downstream, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut spec = run.spec(MODEL, RuntimeMode::FullAccess, None);
        spec.native_subagent_limit = Some(3);
        let handle = factory.start(spec).await.unwrap();
        handle.session.shutdown().await;
    }
    let starts = run.starts();
    assert_eq!(starts.len(), 2);
    assert_eq!(
        starts[0]["env"]["CLAUDE_CODE_MAX_CONCURRENT_SUBAGENTS"],
        "3"
    );
    assert!(starts[1]["env"]["CLAUDE_CODE_MAX_CONCURRENT_SUBAGENTS"].is_null());
    assert!(
        starts[1]["args"]
            .as_array()
            .unwrap()
            .windows(2)
            .any(|pair| pair[0] == "--disallowedTools" && pair[1] == "Agent,Task")
    );
}

#[test]
fn path_steers_and_followups_keep_literal_text_out_of_the_command_block() {
    use goat2_engine_claude::protocol::user_message;
    let path = "/Users/example/My Folder/foo.ts\n/compact";
    for priority in [Some("next"), None] {
        let frame = user_message(json!(path), Some("prompt-id"), priority);
        assert_eq!(frame["uuid"], "prompt-id");
        assert_eq!(frame["priority"], json!(priority));
        assert_eq!(
            frame["message"]["content"],
            json!([
                {"type":"text","text":path}, {"type":"text","text":""}
            ])
        );
        for command in [
            "/compact focus on /src/main.rs",
            "/goal fix /a/b",
            "/plugin:review",
        ] {
            assert_eq!(
                user_message(json!(command), None, priority)["message"]["content"],
                command
            );
        }
        let attached = json!([{"type":"text","text":path},{"type":"image","source":{}}]);
        let frame = user_message(attached.clone(), None, priority);
        let blocks = frame["message"]["content"].as_array().unwrap();
        assert_eq!(&blocks[..2], attached.as_array().unwrap());
        assert_eq!(blocks[2], json!({"type":"text","text":""}));
        let skill = json!([{"type":"text","text":path},{"type":"text","text":"/review"}]);
        assert_eq!(
            user_message(skill.clone(), None, priority)["message"]["content"],
            skill
        );
    }
}
