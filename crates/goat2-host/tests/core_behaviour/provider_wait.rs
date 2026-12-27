//! P0 "A turn waits forever when the model never answers" (docs/backlog/P0.md): the engine's
//! provider retries and the model's silence show on the thread's card (`providerWait`) and as a
//! timeline row; model output ends the wait; a connection retry followed by silence past its
//! budget stops the turn and fails the run with the cause; silence without a retry signal is only
//! shown, and only while nothing (a tool, an approval) is pending; Stop still works. Budgets are
//! shortened here; every deadline is armed only after the fake engine's turn is running.

use goat2_host_mcp_dispatch::HostMcp as _;
use std::cell::RefCell;

use super::*;
use goat2_contracts::{
    ProviderFailure, ProviderFailureClass, ProviderRetry, ProviderWait, ProviderWaitState, RunId,
    TurnItemBody, TurnItemStatus,
};
use goat2_host::api::CardUpdate;
use goat2_host::core::provider_wait::WaitBudgets;
use goat2_host::engine::{EngineEvent, TurnOutcome};

/// The latest `providerWait` the host published for one thread. The actor republishes the card
/// (`Refreshed`, the same cardSeq) with its overlay whenever the wait changes; a store change
/// (`Changed`) carries the stored card, which never holds it (the serving layer overlays it).
struct Waits {
    id: ThreadId,
    rx: RefCell<tokio::sync::broadcast::Receiver<CardUpdate>>,
    last: RefCell<Option<ProviderWait>>,
}

impl Waits {
    fn new(t: &T, id: &ThreadId) -> Self {
        Self {
            id: id.clone(),
            rx: RefCell::new(t.host.watch_cards()),
            last: RefCell::new(None),
        }
    }

    fn now(&self) -> Option<ProviderWait> {
        use tokio::sync::broadcast::error::TryRecvError;
        let mut rx = self.rx.borrow_mut();
        loop {
            match rx.try_recv() {
                Ok(CardUpdate::Refreshed(card)) if card.id == self.id => {
                    *self.last.borrow_mut() = card.provider_wait.clone();
                }
                Ok(_) | Err(TryRecvError::Lagged(_)) => {}
                Err(TryRecvError::Empty | TryRecvError::Closed) => break,
            }
        }
        self.last.borrow().clone()
    }

    fn state(&self) -> Option<ProviderWaitState> {
        self.now().map(|w| w.state)
    }
}

fn budgets(retry_ms: u64, connection_ms: u64, notice_ms: u64) -> WaitBudgets {
    WaitBudgets {
        retry: Duration::from_millis(retry_ms),
        connection_silence: Duration::from_millis(connection_ms),
        silence_notice: Duration::from_millis(notice_ms),
    }
}

fn retry(t: &T, id: &ThreadId, class: ProviderFailureClass, attempt: u32, delay_ms: Option<u64>) {
    assert!(t.fake.emit(
        id,
        EngineEvent::ProviderRetry {
            turn_id: t.fake.active_turn(id).unwrap(),
            failure: ProviderFailure {
                class,
                message: "stream disconnected before completion".into(),
                code: Some("responseStreamDisconnected".into()),
                retryable: Some(true),
                reset_at: None,
                log: None,
            },
            retry: ProviderRetry {
                attempt,
                max_attempts: Some(5),
                retry_delay_ms: delay_ms,
            },
        },
    ));
}

#[tokio::test]
async fn usage_limit_retry_waits_for_the_active_run_to_finish() {
    let t = setup(manual()).await;
    let id = start_user_thread(&t, "ul-active-start", Some("retry me")).await;
    eventually("run active", || running(&t, &id)).await;
    retry(&t, &id, ProviderFailureClass::UsageLimit, 1, None);
    eventually("usage limit is open", || {
        t.host
            .store()
            .fold(&id)
            .unwrap()
            .open_requests
            .iter()
            .any(|r| r.kind == RequestKind::UsageLimit)
    })
    .await;
    let run_id = t.host.store().card(&id).unwrap().active_run_id.unwrap();
    let retry_thread = |key: &str| ClientFrame::RetryThread {
        machine: None,
        req_id: key.into(),
        client_request_id: key.into(),
        thread_id: id.clone(),
        skip_setup: None,
        expected_run_id: Some(run_id.clone()),
    };

    let error = t
        .host
        .command(retry_thread("ul-retry-active"))
        .await
        .unwrap_err();
    assert_eq!(error.reason, "not_allowed");
    assert!(
        error.message.contains("active run") && error.message.contains("usage limit"),
        "{error:?}"
    );

    assert!(t.fake.emit(
        &id,
        EngineEvent::TurnFinished {
            turn_id: t.fake.active_turn(&id).unwrap(),
            outcome: TurnOutcome::Failed {
                reason: "limit".to_owned()
            },
        },
    ));
    eventually("run finished", || {
        finished(&t, &id).iter().any(|run| run.run_id == run_id)
    })
    .await;
    t.host
        .command(retry_thread("ul-retry-finished"))
        .await
        .unwrap();
    eventually("retry starts", || {
        running(&t, &id)
            && t.host.store().card(&id).unwrap().active_run_id.as_ref() != Some(&run_id)
    })
    .await;
}

#[tokio::test]
async fn session_usage_limit_retry_refuses_a_stale_run_id() {
    let t = setup(manual()).await;
    let id = start_user_thread(&t, "ul-session-start", Some("retry the latest run")).await;
    eventually("run active", || running(&t, &id)).await;
    let run_id = t.host.store().card(&id).unwrap().active_run_id.unwrap();
    assert!(t.fake.emit(
        &id,
        EngineEvent::TurnFinished {
            turn_id: t.fake.active_turn(&id).unwrap(),
            outcome: TurnOutcome::Failed {
                reason: "limit".into()
            },
        },
    ));
    eventually("run failed", || {
        finished(&t, &id).iter().any(|run| run.run_id == run_id)
    })
    .await;
    assert!(t.fake.emit(
        &id,
        EngineEvent::UsageLimited {
            turn_id: None,
            message: "session limit".into(),
            reset_at: None
        },
    ));
    eventually("session usage limit is open", || {
        t.host
            .store()
            .fold(&id)
            .unwrap()
            .open_requests
            .iter()
            .any(|r| r.kind == RequestKind::UsageLimit)
    })
    .await;

    let retry_thread = |key: &str, expected_run_id| ClientFrame::RetryThread {
        machine: None,
        req_id: key.into(),
        client_request_id: key.into(),
        thread_id: id.clone(),
        skip_setup: None,
        expected_run_id: Some(expected_run_id),
    };
    let error = t
        .host
        .command(retry_thread("ul-session-stale", RunId::new("older-run")))
        .await
        .unwrap_err();
    assert_eq!(error.reason, "not_allowed");
    assert!(error.message.contains("different run"), "{error:?}");
    t.host
        .command(retry_thread("ul-session-current", run_id))
        .await
        .unwrap();
    eventually("current run can be retried", || running(&t, &id)).await;
}

/// The stored retry rows of a thread: (status, attempt, failure message).
fn retry_rows(t: &T, id: &ThreadId) -> Vec<(TurnItemStatus, u32, String)> {
    events(t, id)
        .into_iter()
        .filter_map(|e| match e {
            LogEvent::ItemCompleted(c) => match c.item.body {
                TurnItemBody::Error {
                    failure,
                    retry: Some(retry),
                } => Some((c.item.status, retry.attempt, failure.message)),
                _ => None,
            },
            _ => None,
        })
        .collect()
}

fn finished(t: &T, id: &ThreadId) -> Vec<goat2_contracts::RunFinished> {
    events(t, id)
        .into_iter()
        .filter_map(|e| match e {
            LogEvent::RunFinished(f) => Some(f),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn a_provider_retry_shows_its_cause_and_attempt_until_the_model_answers() {
    let t = setup_with(manual(), |o| {
        o.provider_wait = budgets(60_000, 60_000, 60_000)
    })
    .await;
    let id = start_user_thread(&t, "pw-recover", Some("go")).await;
    eventually("running", || running(&t, &id)).await;
    let waits = Waits::new(&t, &id);
    retry(&t, &id, ProviderFailureClass::TransportError, 1, Some(2000));
    eventually("retrying 1", || {
        waits
            .now()
            .and_then(|w| w.retry)
            .is_some_and(|r| r.attempt == 1)
    })
    .await;
    let wait = waits.now().unwrap();
    assert_eq!(wait.state, ProviderWaitState::Retrying);
    assert_eq!(
        wait.failure.unwrap().class,
        ProviderFailureClass::TransportError
    );
    assert!(wait.next_retry_at.is_some() && wait.gives_up_at.is_some());
    assert_eq!(wait.run_id, last_run(&t, &id).unwrap());
    // The live row is the running retry.
    assert!(
        t.host.running_items(&id).iter().any(
            |i| matches!(&i.body, TurnItemBody::Error { retry: Some(r), .. } if r.attempt == 1)
        )
    );
    // Agents see it too (MCP thread.read serves the card with its overlays, as fenced).
    let me = caller(&t, &id).await;
    let read = t
        .host
        .mcp()
        .thread_read(
            &me,
            goat2_host::api::ThreadReadArgs {
                thread_id: id.clone(),
                host: None,
                before: None,
                limit: Some(1),
                view: None,
                tail: None,
                after_position: None,
                run_limit: None,
                max_chars_per_item: None,
            },
        )
        .await;
    let SurfaceResult::Ok { value, .. } = read else {
        panic!("{read:?}")
    };
    assert_eq!(
        value["card"]["providerWait"]["state"], "retrying",
        "{value}"
    );
    assert_eq!(
        value["card"]["providerWait"]["retry"]["attempt"], 1,
        "{value}"
    );
    retry(&t, &id, ProviderFailureClass::TransportError, 2, None);
    eventually("retrying 2", || {
        waits
            .now()
            .and_then(|w| w.retry)
            .is_some_and(|r| r.attempt == 2)
    })
    .await;
    // Model output: recovered. The card clears; the row is kept, completed, at attempt 2.
    assert!(t.fake.emit(
        &id,
        EngineEvent::TextDelta {
            turn_id: t.fake.active_turn(&id).unwrap(),
            item_id: "answer".into(),
            text: "back".into(),
        },
    ));
    eventually("recovered", || {
        waits.state().is_none() && !retry_rows(&t, &id).is_empty()
    })
    .await;
    assert_eq!(
        retry_rows(&t, &id),
        vec![(
            TurnItemStatus::Completed,
            2,
            "stream disconnected before completion".into()
        )]
    );
    assert!(t.fake.finish_turn(&id, "done"));
    eventually("run finished", || finished(&t, &id).len() == 1).await;
    assert_eq!(finished(&t, &id)[0].outcome, RunOutcome::Completed);
}

#[tokio::test]
async fn silence_after_a_connection_retry_stops_the_turn_and_fails_the_run_with_the_cause() {
    let t = setup_with(manual(), |o| o.provider_wait = budgets(60_000, 300, 60_000)).await;
    let id = start_user_thread(&t, "pw-stall", None).await;
    let quote = serde_json::json!({ "excerpt": "the quoted words", "messageId": "m-1" });
    let send = serde_json::from_value(serde_json::json!({
        "type": "send_input", "reqId": "q", "clientRequestId": "pw-quote", "threadId": id,
        "text": "go", "mode": "followup", "quotedMessage": quote,
    }))
    .unwrap();
    t.host.command(send).await.unwrap();
    eventually("running", || running(&t, &id)).await;
    let waits = Waits::new(&t, &id);
    retry(&t, &id, ProviderFailureClass::TransportError, 3, None);
    eventually("run failed", || finished(&t, &id).len() == 1).await;
    let end = &finished(&t, &id)[0];
    assert_eq!(end.outcome, RunOutcome::Failed, "{end:?}");
    let reason = end.reason.clone().unwrap();
    assert!(
        reason.starts_with("No answer from the provider for 0 seconds after a connection retry"),
        "{reason}"
    );
    assert!(
        t.fake
            .calls()
            .iter()
            .any(|c| matches!(c, FakeCall::Interrupt { thread_id, .. } if thread_id == &id)),
        "the turn was stopped"
    );
    let rows = retry_rows(&t, &id);
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!((rows[0].0.clone(), rows[0].1), (TurnItemStatus::Failed, 3));
    // The card keeps the exhausted wait (Retry, Change model) until the next run starts.
    eventually("exhausted", || {
        waits.state() == Some(ProviderWaitState::Exhausted)
    })
    .await;
    assert_eq!(waits.now().unwrap().retry.unwrap().attempt, 3);
    // Retry (retry_thread) sends the run's message again, once, and a new run starts.
    let retry_frame = |key: &str| ClientFrame::RetryThread {
        machine: None,
        req_id: format!("r-{key}"),
        client_request_id: key.into(),
        thread_id: id.clone(),
        skip_setup: None,
        expected_run_id: None,
    };
    t.host.command(retry_frame("pw-retry-1")).await.unwrap();
    eventually("next run clears it", || {
        running(&t, &id) && waits.state().is_none()
    })
    .await;
    let sent: Vec<_> = events(&t, &id)
        .into_iter()
        .filter_map(|e| match e {
            LogEvent::InputAccepted(i) if i.client_request_id.starts_with("retry:") => {
                Some((i.text, serde_json::to_value(i.quoted_message).unwrap()))
            }
            _ => None,
        })
        .collect();
    assert_eq!(sent, vec![("go".to_owned(), quote)]);
    // Nothing is shown any more: a second Retry is a workspace retry, refused.
    let refused = t.host.command(retry_frame("pw-retry-2")).await.unwrap_err();
    assert_eq!(refused.reason, "not_allowed", "{refused:?}");
}

#[tokio::test]
async fn silence_without_a_retry_is_shown_only_while_nothing_is_pending() {
    let t = setup_with(manual(), |o| o.provider_wait = budgets(60_000, 60_000, 300)).await;
    let id = start_user_thread(&t, "pw-silent", Some("go")).await;
    eventually("running", || running(&t, &id)).await;
    let waits = Waits::new(&t, &id);
    let turn = t.fake.active_turn(&id).unwrap();
    // A running item (a tool): silence is expected.
    let mut tool = late_text(&id, "tool-1", "working");
    tool.status = TurnItemStatus::Running;
    assert!(t.fake.emit(
        &id,
        EngineEvent::ItemStarted {
            turn_id: turn.clone(),
            item: Box::new(tool.clone()),
        },
    ));
    eventually("tool running", || !t.host.running_items(&id).is_empty()).await;
    tokio::time::sleep(Duration::from_millis(900)).await;
    assert_eq!(waits.state(), None, "a running tool is not silence");
    tool.status = TurnItemStatus::Completed;
    assert!(t.fake.emit(
        &id,
        EngineEvent::ItemCompleted {
            turn_id: turn.clone(),
            item: Box::new(tool),
            locator: None,
        },
    ));
    eventually("silent", || {
        waits.state() == Some(ProviderWaitState::Silent)
    })
    .await;
    let wait = waits.now().unwrap();
    assert!(
        wait.failure.is_none() && wait.gives_up_at.is_none(),
        "{wait:?}"
    );
    // Any engine event ends it; silence never stops the turn.
    assert!(t.fake.emit(
        &id,
        EngineEvent::TextDelta {
            turn_id: turn,
            item_id: "answer".into(),
            text: "here".into(),
        },
    ));
    eventually("answered", || waits.state().is_none()).await;
    assert!(running(&t, &id));
    assert!(finished(&t, &id).is_empty());
}

/// Owner report 2026-12-05 (Desk A): the agent slept 14 minutes on Codex `sleep` while its gate
/// ran, and the composer said "No response from the model". A tool the turn waits on without an
/// item is in flight like a running tool; once it ends, a real stall still shows.
#[tokio::test]
async fn a_tool_the_turn_waits_on_without_an_item_is_not_silence() {
    let t = setup_with(manual(), |o| o.provider_wait = budgets(60_000, 60_000, 300)).await;
    let id = start_user_thread(&t, "pw-sleep", Some("go")).await;
    eventually("running", || running(&t, &id)).await;
    let waits = Waits::new(&t, &id);
    let turn = t.fake.active_turn(&id).unwrap();
    let wait = |waiting: bool| EngineEvent::ToolWait {
        turn_id: turn.clone(),
        item_id: "sleep-1".into(),
        waiting,
    };
    assert!(t.fake.emit(&id, wait(true)));
    tokio::time::sleep(Duration::from_millis(1_200)).await;
    assert_eq!(waits.state(), None, "a sleeping turn is not silent");
    assert!(
        t.host.running_items(&id).is_empty(),
        "never a row of its own"
    );
    assert!(t.fake.emit(&id, wait(false)));
    eventually("silent after the sleep", || {
        waits.state() == Some(ProviderWaitState::Silent)
    })
    .await;
    assert!(running(&t, &id));
}

/// A tool wait whose end never comes (light check P2) is settled once the model writes again:
/// a turn the model answers in waits on no tool, so a later real stall still shows.
#[tokio::test]
async fn model_text_settles_a_tool_wait_whose_end_never_came() {
    let t = setup_with(manual(), |o| o.provider_wait = budgets(60_000, 60_000, 300)).await;
    let id = start_user_thread(&t, "pw-sleep-lost", Some("go")).await;
    eventually("running", || running(&t, &id)).await;
    let waits = Waits::new(&t, &id);
    let turn = t.fake.active_turn(&id).unwrap();
    assert!(t.fake.emit(
        &id,
        EngineEvent::ToolWait {
            turn_id: turn.clone(),
            item_id: "sleep-lost".into(),
            waiting: true,
        },
    ));
    // Command output is no model text: the wait stays open.
    assert!(t.fake.emit(
        &id,
        EngineEvent::ContentDelta {
            turn_id: turn.clone(),
            item_id: "cmd-1".into(),
            stream_kind: goat2_contracts::ContentStreamKind::CommandOutput,
            text: "compiling".into(),
        },
    ));
    tokio::time::sleep(Duration::from_millis(900)).await;
    assert_eq!(waits.state(), None, "still waiting on the sleep");
    assert!(t.fake.emit(
        &id,
        EngineEvent::TextDelta {
            turn_id: turn,
            item_id: "answer".into(),
            text: "back".into(),
        },
    ));
    eventually("silent after the model went quiet again", || {
        waits.state() == Some(ProviderWaitState::Silent)
    })
    .await;
}

/// Any event of the thread is a sign of life (v1 ProviderRetryStallWatch.ts:34-53): an engine
/// event of another turn (a late item, a native subagent's) ends the silence notice.
#[tokio::test]
async fn an_event_of_another_turn_ends_the_silence_notice() {
    let t = setup_with(manual(), |o| o.provider_wait = budgets(60_000, 60_000, 300)).await;
    let id = start_user_thread(&t, "pw-other-turn", Some("go")).await;
    eventually("running", || running(&t, &id)).await;
    let waits = Waits::new(&t, &id);
    eventually("silent", || {
        waits.state() == Some(ProviderWaitState::Silent)
    })
    .await;
    let mut late = late_text(&id, "late-other", "done");
    late.status = TurnItemStatus::Completed;
    assert!(t.fake.emit(
        &id,
        EngineEvent::ItemCompleted {
            turn_id: "an-earlier-turn".into(),
            item: Box::new(late),
            locator: None,
        },
    ));
    eventually("another turn's event ends it", || waits.state().is_none()).await;
    eventually("silent again", || {
        waits.state() == Some(ProviderWaitState::Silent)
    })
    .await;
    assert!(running(&t, &id));
}

/// A message reaching the thread while the run waits (a child's report, a follow-up) is thread
/// activity too: the owner listed child and inbound messages with engine activity.
#[tokio::test]
async fn a_message_reaching_the_thread_ends_the_silence_notice() {
    let t = setup_with(manual(), |o| o.provider_wait = budgets(60_000, 60_000, 300)).await;
    let id = start_user_thread(&t, "pw-inbound", Some("go")).await;
    eventually("running", || running(&t, &id)).await;
    let waits = Waits::new(&t, &id);
    eventually("silent", || {
        waits.state() == Some(ProviderWaitState::Silent)
    })
    .await;
    send(&t, &id, "pw-report", "child report", InputMode::Followup).await;
    eventually("an inbound message ends it", || waits.state().is_none()).await;
    assert!(running(&t, &id));
}

#[tokio::test]
async fn stop_during_a_retry_interrupts_the_run_and_settles_its_row() {
    let t = setup_with(manual(), |o| {
        o.provider_wait = budgets(60_000, 60_000, 60_000)
    })
    .await;
    let id = start_user_thread(&t, "pw-stop", Some("go")).await;
    eventually("running", || running(&t, &id)).await;
    let waits = Waits::new(&t, &id);
    retry(&t, &id, ProviderFailureClass::UsageLimit, 1, Some(30_000));
    eventually("retrying", || {
        waits.state() == Some(ProviderWaitState::Retrying)
    })
    .await;
    t.host
        .command(ClientFrame::StopThread {
            machine: None,
            req_id: "r-pw-stop-stop".into(),
            client_request_id: "pw-stop-stop".into(),
            thread_id: id.clone(),
            expected_run_id: None,
        })
        .await
        .unwrap();
    eventually("stopped", || finished(&t, &id).len() == 1).await;
    assert_eq!(finished(&t, &id)[0].outcome, RunOutcome::Interrupted);
    assert_eq!(
        retry_rows(&t, &id)
            .iter()
            .map(|r| (r.0.clone(), r.1))
            .collect::<Vec<_>>(),
        vec![(TurnItemStatus::Interrupted, 1)]
    );
    eventually("cleared", || waits.state().is_none()).await;
}

#[tokio::test]
async fn a_late_item_is_no_recovery_but_keeps_a_connection_retry_alive_for_a_whole_window() {
    let t = setup_with(manual(), |o| {
        o.provider_wait = budgets(60_000, 3_000, 60_000)
    })
    .await;
    let id = start_user_thread(&t, "pw-late", Some("go")).await;
    eventually("running", || running(&t, &id)).await;
    let waits = Waits::new(&t, &id);
    retry(&t, &id, ProviderFailureClass::TransportError, 1, None);
    eventually("retrying", || {
        waits.state() == Some(ProviderWaitState::Retrying)
    })
    .await;
    let signalled = Instant::now();
    tokio::time::sleep(Duration::from_millis(2_000)).await;
    // A late tool result of the turn before the retry (v1 never recovers on item/completed).
    let mut tool = late_text(&id, "late-tool", "result");
    tool.status = TurnItemStatus::Completed;
    assert!(t.fake.emit(
        &id,
        EngineEvent::ItemCompleted {
            turn_id: t.fake.active_turn(&id).unwrap(),
            item: Box::new(tool),
            locator: None,
        },
    ));
    // Past the first window (3 s from the retry), inside the new one (3 s from the late item).
    tokio::time::sleep_until((signalled + Duration::from_millis(4_000)).into()).await;
    assert!(
        finished(&t, &id).is_empty(),
        "a sign of life moves the window"
    );
    assert_eq!(
        waits.state(),
        Some(ProviderWaitState::Retrying),
        "not a recovery"
    );
    assert!(retry_rows(&t, &id).is_empty(), "no recovered row");
    eventually("run failed", || finished(&t, &id).len() == 1).await;
    assert_eq!(finished(&t, &id)[0].outcome, RunOutcome::Failed);
    assert_eq!(
        retry_rows(&t, &id)
            .iter()
            .map(|r| (r.0.clone(), r.1))
            .collect::<Vec<_>>(),
        vec![(TurnItemStatus::Failed, 1)]
    );
}

#[tokio::test]
async fn a_turn_that_completes_as_the_host_gives_up_completes_the_run_and_clears_the_wait() {
    let t = setup_with(manual(), |o| o.provider_wait = budgets(60_000, 300, 60_000)).await;
    let id = start_user_thread(&t, "pw-race", Some("go")).await;
    eventually("running", || running(&t, &id)).await;
    let waits = Waits::new(&t, &id);
    // The engine takes the stop late, as when its answer was already on the way.
    t.fake.hold_interrupts(true);
    retry(&t, &id, ProviderFailureClass::TransportError, 1, None);
    eventually("gave up", || {
        waits.state() == Some(ProviderWaitState::Exhausted)
    })
    .await;
    eventually("stop sent", || {
        t.fake
            .calls()
            .iter()
            .any(|c| matches!(c, FakeCall::Interrupt { thread_id, .. } if thread_id == &id))
    })
    .await;
    assert!(
        retry_rows(&t, &id).is_empty(),
        "the row waits for the turn's end"
    );
    assert!(t.fake.finish_turn(&id, "made it"));
    eventually("run finished", || finished(&t, &id).len() == 1).await;
    assert_eq!(finished(&t, &id)[0].outcome, RunOutcome::Completed);
    assert_eq!(
        retry_rows(&t, &id)
            .iter()
            .map(|r| (r.0.clone(), r.1))
            .collect::<Vec<_>>(),
        vec![(TurnItemStatus::Completed, 1)]
    );
    eventually("cleared", || waits.state().is_none()).await;
    // Nothing to send again: Retry is a workspace retry, refused.
    let refused = t
        .host
        .command(ClientFrame::RetryThread {
            machine: None,
            req_id: "r-pw-race-retry".into(),
            client_request_id: "pw-race-retry".into(),
            thread_id: id.clone(),
            skip_setup: None,
            expected_run_id: None,
        })
        .await
        .unwrap_err();
    assert_eq!(refused.reason, "not_allowed", "{refused:?}");
}
