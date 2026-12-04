//! stop_agents (lane C C5-12) and the fenced interrupt under it (Host::interrupt_thread): a thread
//! target interrupts only the run the client saw, holds that child's queue like stop_thread and
//! never stops a thread's wait-mode children; "stopped" only once run.finished is written.

use super::*;
use goat2_contracts::{CommandValue, EngineDriver, RunId, StopAgentStatus, StopAgentTarget};
use goat2_host::api::{InterruptArgs, InterruptStatus, Reason};

fn active(t: &T, id: &ThreadId) -> Option<RunId> {
    t.host.store().fold(id).and_then(|f| f.active_run_id)
}

fn finished(t: &T, id: &ThreadId, run: &RunId) -> Option<goat2_contracts::RunFinished> {
    events(t, id).into_iter().find_map(|e| match e {
        LogEvent::RunFinished(f) if &f.run_id == run => Some(f),
        _ => None,
    })
}

async fn stop_agents(
    t: &T,
    key: &str,
    parent: &ThreadId,
    targets: Vec<StopAgentTarget>,
) -> Result<CommandValue, goat2_contracts::CommandError> {
    t.host
        .command(ClientFrame::StopAgents {
            machine: None,
            req_id: format!("r-{key}"),
            client_request_id: key.into(),
            thread_id: parent.clone(),
            targets,
        })
        .await
}

fn statuses(value: &CommandValue) -> Vec<(StopAgentStatus, Option<RunId>)> {
    value
        .stop_agents
        .as_ref()
        .expect("stopAgents")
        .iter()
        .map(|r| (r.status.clone(), r.run_id.clone()))
        .collect()
}

async fn async_child(t: &T, me: &Caller, task: &str) -> ThreadId {
    let id = child_id(
        &t.host
            .thread_start(
                me,
                ThreadStartMcpInput {
                    interaction_mode: None,
                    task: task.into(),
                    ..thread_start_input("")
                },
            )
            .await,
    );
    eventually("child running", || {
        running(t, &id) && active(t, &id).is_some()
    })
    .await;
    id
}

#[tokio::test]
async fn stop_agents_interrupts_the_fenced_child_run_and_holds_its_queue() {
    let t = setup(manual()).await;
    let bot = main_bot(&t);
    send(&t, &bot, "s-1", "work", InputMode::Followup).await;
    eventually("bot running", || running(&t, &bot)).await;
    let me = caller(&t, &bot).await;
    let child = async_child(&t, &me, "child").await;
    let other = async_child(&t, &me, "other").await;
    send(&t, &child, "c-2", "queued meanwhile", InputMode::Followup).await;
    let stranger = start_user_thread(&t, "stranger", Some("hi")).await;
    eventually("stranger running", || {
        running(&t, &stranger) && active(&t, &stranger).is_some()
    })
    .await;
    let (child_run, bot_run) = (active(&t, &child).unwrap(), active(&t, &bot).unwrap());
    let stranger_run = active(&t, &stranger).unwrap();
    let targets = vec![
        StopAgentTarget::Thread {
            thread_id: child.clone(),
            expected_run_id: child_run.clone(),
        },
        // A run the client did not see is never stopped.
        StopAgentTarget::Thread {
            thread_id: other.clone(),
            expected_run_id: RunId::new("run_not_this_one"),
        },
        // Not a child of the parent.
        StopAgentTarget::Thread {
            thread_id: stranger.clone(),
            expected_run_id: stranger_run,
        },
        StopAgentTarget::Native {
            driver: EngineDriver::Codex,
            subagent_id: "sub-1".into(),
            expected_run_id: bot_run,
        },
        StopAgentTarget::Native {
            driver: EngineDriver::Codex,
            subagent_id: "sub-2".into(),
            expected_run_id: RunId::new("run_not_this_one"),
        },
    ];
    let value = stop_agents(&t, "sa-1", &bot, targets.clone())
        .await
        .unwrap();
    assert_eq!(
        statuses(&value),
        vec![
            (StopAgentStatus::Stopped, Some(child_run.clone())),
            (StopAgentStatus::NotRunning, None),
            (StopAgentStatus::Failed, None),
            (StopAgentStatus::Unsupported, None),
            (StopAgentStatus::NotRunning, None),
        ]
    );
    assert_eq!(
        value
            .stop_agents
            .as_ref()
            .unwrap()
            .iter()
            .map(|r| r.target.clone())
            .collect::<Vec<_>>(),
        targets
    );
    // "stopped" means the run already ended when the answer came.
    let ended = finished(&t, &child, &child_run).expect("run.finished before the answer");
    assert_eq!(ended.outcome, RunOutcome::Interrupted);
    assert_eq!(ended.reason, None, "no reason fabricated");
    assert_eq!(ended.stopped_by, Some(goat2_contracts::StoppedBy::Person));
    assert_eq!(
        (
            running(&t, &other),
            running(&t, &stranger),
            running(&t, &bot)
        ),
        (true, true, true)
    );
    // The child's queue is held like stop_thread's until resume_queue.
    tokio::time::sleep(Duration::from_millis(250)).await;
    assert_eq!(turns(&t, &child).len(), 1, "queue held after stop_agents");
    assert_eq!(active(&t, &child), None);
    // A repeat with the same key runs again (never replayed) and stops nothing more.
    let again = stop_agents(&t, "sa-1", &bot, targets).await.unwrap();
    assert_eq!(statuses(&again)[0], (StopAgentStatus::NotRunning, None));
    assert_eq!(again.deduped, None);
    t.host
        .command(ClientFrame::ResumeQueue {
            machine: None,
            req_id: "r".into(),
            client_request_id: "resume-1".into(),
            thread_id: child.clone(),
        })
        .await
        .unwrap();
    eventually("queue resumed", || turns(&t, &child).len() == 2).await;
}

#[tokio::test]
async fn interrupt_thread_is_fenced_on_its_run_and_without_hold_starts_the_queue() {
    let t = setup(manual()).await;
    let id = start_user_thread(&t, "u", Some("first")).await;
    eventually("running", || running(&t, &id) && active(&t, &id).is_some()).await;
    let first = active(&t, &id).unwrap();
    send(&t, &id, "u-2", "queued", InputMode::Followup).await;
    let args = |run_id: Option<RunId>, reason: Option<&str>| InterruptArgs {
        thread_id: id.clone(),
        run_id,
        reason: reason.map(str::to_owned),
        stopped_by: None,
        stop_cascade: false,
        client_request_id: None,
    };
    let out = t
        .host
        .interrupt_thread(args(Some(first.clone()), Some("person asked")), false)
        .await
        .unwrap();
    assert_eq!(out.status, InterruptStatus::Interrupted);
    assert_eq!(out.run_id.as_ref(), Some(&first));
    assert!(out.children_stopped.is_empty());
    // Without hold the queued input starts the next run.
    eventually("next run", || {
        turns(&t, &id).len() == 2 && active(&t, &id).is_some_and(|r| r != first)
    })
    .await;
    let second = active(&t, &id).unwrap();
    let ended = finished(&t, &id, &first).unwrap();
    assert_eq!(ended.reason.as_deref(), Some("person asked"));
    assert_eq!(ended.stopped_by, None, "nobody named");
    // The replacement run is never stopped by a fence on the old one.
    let out = t
        .host
        .interrupt_thread(args(Some(first.clone()), None), true)
        .await
        .unwrap();
    assert_eq!(out.status, InterruptStatus::AlreadyFinished);
    assert_eq!(out.run_id.as_ref(), Some(&second), "names the replacement");
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(active(&t, &id), Some(second.clone()));
    assert!(running(&t, &id));
    // No run named: the active one.
    let out = t
        .host
        .interrupt_thread(args(None, None), true)
        .await
        .unwrap();
    assert_eq!(
        (out.status, out.run_id),
        (InterruptStatus::Interrupted, Some(second))
    );
    eventually("ended", || active(&t, &id).is_none()).await;
    let out = t
        .host
        .interrupt_thread(args(None, None), true)
        .await
        .unwrap();
    assert_eq!(out.status, InterruptStatus::NothingToInterrupt);
    let mut cascade = args(None, None);
    cascade.stop_cascade = true;
    let refused = t.host.interrupt_thread(cascade, false).await.unwrap_err();
    assert_eq!(refused.code, Reason::NotAvailable);
}

#[tokio::test]
async fn stop_agents_answers_stopping_while_the_run_has_not_ended() {
    let t = setup_with(manual(), |o| {
        o.stop_agents_wait = Duration::from_millis(300)
    })
    .await;
    let bot = main_bot(&t);
    send(&t, &bot, "s-1", "work", InputMode::Followup).await;
    eventually("bot running", || running(&t, &bot)).await;
    let me = caller(&t, &bot).await;
    let child = async_child(&t, &me, "child").await;
    let run = active(&t, &child).unwrap();
    t.fake.hold_interrupts(true);
    let target = vec![StopAgentTarget::Thread {
        thread_id: child.clone(),
        expected_run_id: run.clone(),
    }];
    let value = stop_agents(&t, "sa-1", &bot, target.clone()).await.unwrap();
    assert_eq!(
        statuses(&value),
        vec![(StopAgentStatus::Stopping, Some(run.clone()))]
    );
    assert_eq!(active(&t, &child), Some(run.clone()));
    assert_eq!(t.fake.release_interrupts(&child), 1);
    eventually("run ended", || active(&t, &child).is_none()).await;
    let value = stop_agents(&t, "sa-2", &bot, target).await.unwrap();
    assert_eq!(statuses(&value), vec![(StopAgentStatus::NotRunning, None)]);
    let missing = stop_agents(
        &t,
        "sa-3",
        &ThreadId::new("thread_missing"),
        vec![StopAgentTarget::Thread {
            thread_id: child,
            expected_run_id: run,
        }],
    )
    .await
    .unwrap_err();
    assert_eq!(missing.reason, "thread_not_found");
}

/// No cascade: a thread waiting on a child is interrupted, the wait ends with its run and the child
/// keeps running; with hold the parent's queued input stays queued until resume_queue.
#[tokio::test]
async fn an_interrupt_never_stops_wait_mode_children() {
    let t = setup(manual()).await;
    // The Part 1 queue rule on a bot thread (v1 queues behind a running turn); steering a
    // person's message into a bot turn is covered in bot_runtime.rs.
    t.fake.without_steering();
    let bot = main_bot(&t);
    send(&t, &bot, "s-1", "work", InputMode::Followup).await;
    eventually("bot running", || running(&t, &bot)).await;
    let me = caller(&t, &bot).await;
    let host = t.host.clone();
    let wait_call = tokio::spawn(async move {
        host.thread_start(
            &me,
            ThreadStartMcpInput {
                interaction_mode: None,
                task: "wait".into(),
                mode: Some(StartMode::Wait),
                ..thread_start_input("")
            },
        )
        .await
    });
    eventually("child exists", || {
        t.host
            .store()
            .cards()
            .iter()
            .any(|c| c.kind == ThreadKind::Worker)
    })
    .await;
    let child = t
        .host
        .store()
        .cards()
        .into_iter()
        .find(|c| c.kind == ThreadKind::Worker)
        .unwrap()
        .id;
    eventually("child running", || running(&t, &child)).await;
    send(&t, &bot, "s-2", "queued meanwhile", InputMode::Followup).await;
    let run = active(&t, &bot).unwrap();
    let out = t
        .host
        .interrupt_thread(
            InterruptArgs {
                thread_id: bot.clone(),
                run_id: Some(run.clone()),
                reason: None,
                stopped_by: None,
                stop_cascade: false,
                client_request_id: None,
            },
            true,
        )
        .await
        .unwrap();
    assert_eq!(out.status, InterruptStatus::Interrupted);
    assert!(out.children_stopped.is_empty());
    eventually("bot run ended", || finished(&t, &bot, &run).is_some()).await;
    tokio::time::timeout(WAIT, wait_call)
        .await
        .expect("the wait ended with the run")
        .unwrap();
    tokio::time::sleep(Duration::from_millis(250)).await;
    assert!(running(&t, &child), "the wait-mode child keeps running");
    assert!(!shut_down(&t, &child));
    assert_eq!(turns(&t, &bot).len(), 1, "queue held");
    t.host
        .command(ClientFrame::ResumeQueue {
            machine: None,
            req_id: "r".into(),
            client_request_id: "resume-1".into(),
            thread_id: bot.clone(),
        })
        .await
        .unwrap();
    eventually("queue resumed", || turns(&t, &bot).len() == 2).await;
}

/// C5-12: the reply is never shared. Two identical calls at once each run and re-read (neither is
/// marked deduped), and the run gets one engine interrupt, not two.
#[tokio::test]
async fn identical_concurrent_stop_agents_each_re_read() {
    let t = setup_with(manual(), |o| {
        o.stop_agents_wait = Duration::from_millis(400)
    })
    .await;
    let bot = main_bot(&t);
    send(&t, &bot, "s-1", "work", InputMode::Followup).await;
    eventually("bot running", || running(&t, &bot)).await;
    let me = caller(&t, &bot).await;
    let child = async_child(&t, &me, "child").await;
    let run = active(&t, &child).unwrap();
    t.fake.hold_interrupts(true);
    let target = vec![StopAgentTarget::Thread {
        thread_id: child.clone(),
        expected_run_id: run.clone(),
    }];
    let (a, b) = tokio::join!(
        stop_agents(&t, "same-key", &bot, target.clone()),
        stop_agents(&t, "same-key", &bot, target.clone())
    );
    for value in [a.unwrap(), b.unwrap()] {
        assert_eq!(value.deduped, None, "never shared");
        assert_eq!(
            statuses(&value),
            vec![(StopAgentStatus::Stopping, Some(run.clone()))]
        );
    }
    let interrupts = t
        .fake
        .calls()
        .into_iter()
        .filter(|c| matches!(c, FakeCall::Interrupt { thread_id, .. } if *thread_id == child))
        .count();
    assert_eq!(interrupts, 1, "one engine interrupt for the run");
    // The key still reserves its arguments.
    let conflict = stop_agents(
        &t,
        "same-key",
        &bot,
        vec![StopAgentTarget::Thread {
            thread_id: child.clone(),
            expected_run_id: RunId::new("run_other"),
        }],
    )
    .await
    .unwrap_err();
    assert_eq!(conflict.reason, "idempotency_conflict");
    t.fake.release_interrupts(&child);
    eventually("run ended", || active(&t, &child).is_none()).await;
}
