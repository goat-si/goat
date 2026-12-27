//! A Claude workflow run over the wire: it outlives its turn, asks, takes option changes, stops and
//! crashes inside one CLI process.

mod support;

use goat2_contracts::{
    ProviderOptionSelection, ProviderOptionSelectionValue, RequestOutcome, RuntimeMode, TurnItem,
    TurnItemBody, TurnItemStatus,
};
use goat2_engine_api::{
    EngineError, EngineEvent, EngineFactory, EngineHandle, EngineInput, EngineSession,
    RequestAnswer, TurnOutcome, TurnSettings, TurnStartResult,
};
use goat2_engine_claude::WorkflowAgentState;
use support::*;

const MODEL: &str = "claude-sonnet-5-5";
const PROMPT: &str = "Review the crate.";
const MODE: RuntimeMode = RuntimeMode::ApprovalRequired;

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

/// Low effort with ultracode on.
fn other_options() -> TurnSettings {
    let mut changed = settings(MODEL, MODE);
    changed.model_selection.options = Some(vec![
        ProviderOptionSelection {
            id: "effort".into(),
            value: ProviderOptionSelectionValue::Text("low".into()),
        },
        ProviderOptionSelection {
            id: "ultracode".into(),
            value: ProviderOptionSelectionValue::Flag(true),
        },
    ]);
    changed
}

fn accepted(result: TurnStartResult) -> String {
    match result {
        TurnStartResult::Accepted { turn_id } => turn_id,
        other => panic!("turn not accepted: {other:?}"),
    }
}

fn declined(result: TurnStartResult) -> String {
    match result {
        TurnStartResult::Declined { reason } => reason,
        other => panic!("turn not declined: {other:?}"),
    }
}

fn release(run: &Run, file: &str) {
    std::fs::write(run.dir.join(file), "").unwrap();
}

fn workflow_item(events: &[EngineEvent]) -> Option<&TurnItem> {
    events.iter().find_map(|event| match event {
        EngineEvent::ItemCompleted { item, .. }
            if matches!(item.body, TurnItemBody::Subagent { .. }) =>
        {
            Some(&**item)
        }
        _ => None,
    })
}

fn told(events: &[EngineEvent], id: &str) -> Vec<TurnItemStatus> {
    events
        .iter()
        .filter_map(|event| match event {
            EngineEvent::SubagentUpdate {
                subagent_id,
                status,
                ..
            } if subagent_id == id => Some(status.clone()),
            _ => None,
        })
        .collect()
}

async fn launch(run: &Run) -> (EngineHandle, String, Vec<EngineEvent>) {
    let mut handle = run.start(MODEL, MODE, None).await;
    let first = settings(MODEL, MODE);
    let turn_id = accepted(handle.session.start_turn(input(PROMPT), &first).await);
    let events = until_finished(&mut handle).await;
    (handle, turn_id, events)
}

#[tokio::test]
async fn a_workflow_outlives_its_turn_asks_and_ends_with_claudes_own_turn() {
    let run = Run::new("wire/workflow_outlives_turn.ndjson");
    let (mut handle, turn_id, first) = launch(&run).await;
    assert!(first.iter().any(
        |event| matches!(event, EngineEvent::ItemStarted { item, .. }
        if matches!(item.body, TurnItemBody::Subagent { .. }))
    ));
    assert!(
        workflow_item(&first).is_none(),
        "the launch does not close the row"
    );

    let asked = until(&mut handle, |event| {
        matches!(event, EngineEvent::SessionRequestOpened { .. })
    })
    .await;
    assert_eq!(told(&asked, "a1"), vec![TurnItemStatus::Running]);
    assert_eq!(told(&asked, "a2"), vec![TurnItemStatus::Pending]);
    assert!(handle.session.has_pending_background_work());
    let full_access = settings(MODEL, RuntimeMode::FullAccess);
    let refused = declined(
        handle
            .session
            .start_turn(input("Next."), &full_access)
            .await,
    );
    assert!(refused.contains("workflow"), "{refused}");
    let accept = RequestAnswer {
        outcome: RequestOutcome::Accept,
        text: None,
        answers: None,
    };
    handle.session.answer_request("bg_1", accept).await.unwrap();

    release(&run, "finish");
    let ended = until(&mut handle, |event| {
        matches!(event, EngineEvent::ItemCompleted { .. })
    })
    .await;
    assert_eq!(told(&ended, "a1"), vec![TurnItemStatus::Completed]);
    assert_eq!(told(&ended, "a2"), vec![TurnItemStatus::Failed]);
    let item = workflow_item(&ended).expect("the finished run");
    assert_eq!(item.status, TurnItemStatus::Completed);
    assert_eq!(item.provider_turn_id.as_deref(), Some(turn_id.as_str()));
    assert!(
        matches!(&item.body, TurnItemBody::Subagent { result: Some(text), duration_ms: Some(1200), .. }
        if text == "Reviewed 2 files")
    );
    assert!(
        handle.session.has_pending_background_work(),
        "kept for Claude's own turn"
    );

    release(&run, "wake");
    let offered = until(&mut handle, |event| {
        matches!(event, EngineEvent::ContinuationRequested { .. })
    })
    .await;
    let Some(EngineEvent::ContinuationRequested { key, .. }) = offered.last() else {
        unreachable!()
    };
    let same = settings(MODEL, MODE);
    accepted(
        handle
            .session
            .start_continuation(key, input(""), &same)
            .await,
    );
    until_finished(&mut handle).await;
    assert!(
        !handle.session.has_pending_background_work(),
        "nothing keeps it any more"
    );
    assert_eq!(run.starts().len(), 1, "one process all along");
    handle.session.shutdown().await;
    run.assert_replayed(1);
}

#[tokio::test]
async fn a_crash_interrupts_the_workflow_before_the_session_ends() {
    let run = Run::new("wire/workflow_crash.ndjson");
    let (mut handle, _, _) = launch(&run).await;
    until(&mut handle, |event| {
        matches!(event, EngineEvent::SubagentUpdate { subagent_id, .. } if subagent_id == "a2")
    })
    .await;
    release(&run, "crash");
    let events = until(&mut handle, |event| {
        matches!(event, EngineEvent::Exited { .. })
    })
    .await;
    assert_eq!(told(&events, "a1"), vec![TurnItemStatus::Interrupted]);
    assert!(told(&events, "a2").is_empty(), "it was done");
    let item = workflow_item(&events).expect("the interrupted run");
    assert_eq!(item.status, TurnItemStatus::Interrupted);
    let TurnItemBody::Subagent {
        result: Some(result),
        ..
    } = &item.body
    else {
        panic!("{:?}", item.body);
    };
    assert!(result.contains("session_restarted"), "{result}");
    assert!(
        result.contains("out of memory") && result.contains("wf_run1"),
        "{result}"
    );
    assert!(!format!("{events:?}").contains(MCP_TOKEN));
    handle.session.shutdown().await;
}

#[tokio::test]
async fn options_change_on_the_live_process_beside_a_workflow() {
    let run = Run::new("wire/workflow_live_options.ndjson");
    let (mut handle, _, _) = launch(&run).await;
    for prompt in ["two", "three"] {
        accepted(
            handle
                .session
                .start_turn(input(prompt), &other_options())
                .await,
        );
        let events = until_finished(&mut handle).await;
        assert!(matches!(
            events.last(),
            Some(EngineEvent::TurnFinished {
                outcome: TurnOutcome::Done,
                ..
            })
        ));
    }
    until(&mut handle, |event| {
        matches!(event, EngineEvent::ItemCompleted { .. })
    })
    .await;
    assert_eq!(run.starts().len(), 1);
    handle.session.shutdown().await;
    run.assert_replayed(1);
}

#[tokio::test]
async fn an_older_cli_restarts_for_options_but_never_over_a_workflow() {
    let run = Run::new("wire/workflow_options_unsupported.ndjson");
    let (mut handle, _, _) = launch(&run).await;
    for _ in 0..2 {
        let refused = declined(
            handle
                .session
                .start_turn(input("two"), &other_options())
                .await,
        );
        assert!(refused.contains("workflow"), "{refused}");
    }
    let asked = |run: &Run| {
        let frames = run.stdin_frames();
        frames
            .iter()
            .filter(|f| f["request"]["subtype"] == "apply_flag_settings")
            .count()
    };
    assert_eq!(asked(&run), 1, "the refusal is remembered");
    let unsupported = handle.session.set_config(&other_options()).await;
    assert!(
        matches!(unsupported, Err(EngineError::Unsupported(_))),
        "{unsupported:?}"
    );
    release(&run, "stop");
    until(&mut handle, |event| {
        matches!(event, EngineEvent::ItemCompleted { .. })
    })
    .await;
    accepted(
        handle
            .session
            .start_turn(input("two"), &other_options())
            .await,
    );
    until_finished(&mut handle).await;
    assert_eq!(asked(&run), 1);
    assert_eq!(run.starts().len(), 2);
    handle.session.shutdown().await;
    run.assert_replayed(2);
}

/// A model change Claude never answered would end the process to get back to a known state. Beside
/// a workflow the process stays, and the next turn states the model and mode again first.
#[tokio::test]
async fn an_unanswered_model_change_does_not_end_a_workflow() {
    let run = Run::new("wire/workflow_unconfirmed_model.ndjson");
    let mut factory = run.factory();
    factory.options.control_timeout = std::time::Duration::from_millis(1_500);
    let mut handle = factory.start(run.spec(MODEL, MODE, None)).await.unwrap();
    accepted(
        handle
            .session
            .start_turn(input(PROMPT), &settings(MODEL, MODE))
            .await,
    );
    until_finished(&mut handle).await;
    let other = settings("claude-sonnet-5", MODE);
    let unanswered = declined(handle.session.start_turn(input("two"), &other).await);
    assert!(unanswered.contains("timeout"), "{unanswered}");
    assert!(handle.session.has_pending_background_work() && !handle.session.is_exited());
    // The workflow goes on, so the recorded mode and model are stated again without a next turn.
    sent(&run, "set_permission_mode", 1).await;
    sent(&run, "set_model", 2).await;
    let same = settings(MODEL, MODE);
    accepted(handle.session.start_turn(input("two"), &same).await);
    until_finished(&mut handle).await;
    release(&run, "stop");
    until(&mut handle, |event| {
        matches!(event, EngineEvent::ItemCompleted { .. })
    })
    .await;
    assert_eq!(run.starts().len(), 1);
    handle.session.shutdown().await;
    run.assert_replayed(1);
}

/// Waits (bounded) until Claude was sent `count` control requests of `subtype`.
async fn sent(run: &Run, subtype: &str, count: usize) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let seen = || {
        let frames = run.stdin_frames();
        let matching = frames.iter().filter(|f| f["request"]["subtype"] == subtype);
        matching.count()
    };
    while seen() < count {
        assert!(
            std::time::Instant::now() < deadline,
            "no {subtype} number {count}"
        ); // discipline-allow: test-wall-clock bounded wait for the fake CLI
        tokio::time::sleep(std::time::Duration::from_millis(20)).await; // discipline-allow: test-fixed-sleep bounded poll interval inside a deadline loop
    }
}

/// The same for options: beside a workflow the recorded ones are stated again at once, and without
/// one the process ends, so none runs with options GOAT does not know of.
#[tokio::test]
async fn unanswered_options_are_never_left_unknown() {
    let run = Run::new("wire/workflow_unconfirmed_options.ndjson");
    let mut factory = run.factory();
    factory.options.control_timeout = std::time::Duration::from_millis(1_500);
    let mut handle = factory.start(run.spec(MODEL, MODE, None)).await.unwrap();
    let same = settings(MODEL, MODE);
    accepted(handle.session.start_turn(input(PROMPT), &same).await);
    until_finished(&mut handle).await;
    let refused = declined(
        handle
            .session
            .start_turn(input("two"), &other_options())
            .await,
    );
    assert!(refused.contains("workflow"), "{refused}");
    sent(&run, "apply_flag_settings", 2).await;
    accepted(handle.session.start_turn(input("two"), &same).await);
    until_finished(&mut handle).await;
    let frames = run.stdin_frames();
    let sent: Vec<_> = frames
        .iter()
        .filter(|f| f["request"]["subtype"] == "apply_flag_settings")
        .map(|f| &f["request"]["settings"])
        .collect();
    assert_eq!(sent.len(), 2);
    let restated = sent[1].as_object().unwrap();
    for key in ["effortLevel", "fastMode", "ultracode"] {
        assert!(restated.contains_key(key), "{restated:?}");
    }
    assert_ne!(restated["effortLevel"], "low");
    assert_ne!(restated["ultracode"], true);
    release(&run, "stop");
    until(&mut handle, |event| {
        matches!(event, EngineEvent::ItemCompleted { .. })
    })
    .await;
    assert_eq!(run.starts().len(), 1);
    handle.session.shutdown().await;
    run.assert_replayed(1);

    let run = Run::new("wire/set_config_options_unconfirmed.ndjson");
    let mut factory = run.factory();
    factory.options.control_timeout = std::time::Duration::from_millis(1_500);
    let spec = run.spec(MODEL, RuntimeMode::FullAccess, None);
    let mut handle = factory.start(spec).await.unwrap();
    let mut changed = other_options();
    changed.runtime_mode = RuntimeMode::FullAccess;
    let unanswered = handle.session.set_config(&changed).await;
    assert!(
        matches!(unanswered, Err(EngineError::Transport(_))),
        "{unanswered:?}"
    );
    until(&mut handle, |event| {
        matches!(event, EngineEvent::Exited { .. })
    })
    .await;
}

/// A refused value is no proof that the unanswered change did nothing: no turn starts until the
/// recorded options are confirmed.
#[tokio::test]
async fn refused_options_stay_unknown_until_confirmed() {
    let run = Run::new("wire/workflow_refused_options.ndjson");
    let mut factory = run.factory();
    factory.options.control_timeout = std::time::Duration::from_millis(1_500);
    let mut handle = factory.start(run.spec(MODEL, MODE, None)).await.unwrap();
    let same = settings(MODEL, MODE);
    accepted(handle.session.start_turn(input(PROMPT), &same).await);
    until_finished(&mut handle).await;
    declined(
        handle
            .session
            .start_turn(input("two"), &other_options())
            .await,
    );
    // The session states them again by itself too, so either meets the refusal. The replay accepts
    // the prompt only after the confirmation.
    let mut start = handle.session.start_turn(input("two"), &same).await;
    if let TurnStartResult::Declined { reason } = &start {
        assert!(reason.contains("not supported by this model"), "{reason}");
        start = handle.session.start_turn(input("two"), &same).await;
    }
    accepted(start);
    until_finished(&mut handle).await;
    release(&run, "stop");
    until(&mut handle, |event| {
        matches!(event, EngineEvent::ItemCompleted { .. })
    })
    .await;
    assert_eq!(run.starts().len(), 1);
    handle.session.shutdown().await;
    run.assert_replayed(1);
}

#[tokio::test]
async fn a_stopped_workflow_keeps_its_own_failures_and_no_lease() {
    let run = Run::new("wire/workflow_stop.ndjson");
    let (session, mut events, _) = run
        .factory()
        .start_claude_session(run.spec(MODEL, MODE, None))
        .await
        .unwrap();
    accepted(
        session
            .start_turn(input(PROMPT), &settings(MODEL, MODE))
            .await,
    );
    let mut wait_for = async |done: &dyn Fn(&EngineEvent) -> bool| {
        loop {
            let event = tokio::time::timeout(std::time::Duration::from_secs(10), events.recv());
            let event = event
                .await
                .expect("event within 10 s")
                .expect("events open");
            if done(&event) {
                return;
            }
        }
    };
    wait_for(&|event| matches!(event, EngineEvent::SubagentUpdate { subagent_id, .. } if subagent_id == "a2")).await;
    assert!(matches!(
        session.stop_subagent("a2").await,
        Err(EngineError::Unsupported(_))
    ));
    assert!(matches!(
        session.stop_task("wf_task1").await,
        Err(EngineError::Transport(_))
    ));
    assert!(!session.workflows()[0].stopped_by_user);
    session.stop_subagent("toolu_wf1").await.unwrap();
    wait_for(&|event| {
        matches!(event, EngineEvent::ItemCompleted { item, .. }
        if item.status == TurnItemStatus::Cancelled)
    })
    .await;
    assert!(!session.has_pending_background_work());
    // It ended, so nothing is asked of Claude.
    assert!(matches!(
        session.stop_subagent("toolu_wf1").await,
        Err(EngineError::Unavailable(_))
    ));
    let workflow = &session.workflows()[0];
    assert!(workflow.stopped_by_user);
    let states: Vec<_> = workflow.agents.iter().map(|agent| agent.state).collect();
    assert_eq!(
        states,
        vec![WorkflowAgentState::Failed, WorkflowAgentState::Stopped]
    );

    let output = session.get_task_output("bash_1").await.unwrap();
    assert!(output.output.starts_with("listening with ") && !output.output.contains(MCP_TOKEN));
    assert_eq!((output.total_bytes, output.truncated), (Some(9000), true));
    assert!(matches!(
        session.get_task_output("bash_1").await,
        Err(EngineError::Transport(_))
    ));
    assert_eq!(
        session.read_task_output("bash_1").await,
        Ok(None),
        "Claude keeps no output for it"
    );
    assert!(session.get_task_output(" ").await.is_err());
    session.shutdown().await;
    run.assert_replayed(1);
}
