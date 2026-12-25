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
            .mcp()
            .thread_start(
                me,
                ThreadStartMcpInput {
                    capabilities: None,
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
            expected_queue_revision: None,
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
        host.mcp()
            .thread_start(
                &me,
                ThreadStartMcpInput {
                    capabilities: None,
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
            expected_queue_revision: None,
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

async fn setup_many_runs(max_runs: usize) -> T {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    let fake = FakeEngine::new(manual());
    let (store, report) = LaneAStore::open(&path).unwrap();
    let settled: Vec<ThreadId> = report
        .settled
        .iter()
        .map(|s| ThreadId::new(s.thread_id.clone()))
        .collect();
    let store = Arc::new(store);
    let stall = StallRecorder::open(&path).unwrap();
    let mut o = opts(&path, 1);
    o.max_runs = Some(max_runs);
    let host = Host::open(o, store, Arc::new(fake.clone()), stall).unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&settled).await.unwrap();
    T {
        host,
        fake,
        _dir: Some(dir),
    }
}

fn create_child_with_parent(
    t: &T,
    id: &str,
    parent: &ThreadId,
    kind: ThreadKind,
    template: &goat2_contracts::ThreadCard,
) -> ThreadId {
    let tid = ThreadId::new(id);
    t.host
        .create(
            &tid,
            goat2_contracts::ThreadCreated {
                capability_ceiling: None,
                kind,
                title: id.into(),
                project_id: template.project_id.clone(),
                bot_id: None,
                parent: Some(goat2_contracts::ParentRef {
                    thread_id: parent.clone(),
                    by_item_id: format!("item-{id}").into(),
                    wake_policy: Default::default(),
                }),
                launched_by: None,
                side_chat_of: None,
                forked_from: None,
                engine_ref: None,
                workspace: None,
                client_request_id: None,
                request_hash: None,
                engine: template.engine.clone(),
                follow_up_mode: goat2_contracts::FollowUpMode::Followup,
                bot_work_kind: None,
                google_workspace_connectors: None,
            },
        )
        .unwrap();
    tid
}

#[tokio::test]
async fn stop_agents_on_child_stops_wait_mode_and_async_grandchildren_and_holds_queues() {
    let t = setup_many_runs(8).await;
    t.fake.without_steering();
    let bot = main_bot(&t);
    send(&t, &bot, "bot-start", "parent work", InputMode::Followup).await;
    eventually("bot running", || running(&t, &bot)).await;
    let bot_card = t.host.store().card(&bot).unwrap();
    let me_bot = caller(&t, &bot).await;

    let sibling = async_child(&t, &me_bot, "sibling").await;
    let unrelated = start_user_thread(&t, "unrelated", Some("unrelated work")).await;
    let child = create_child_with_parent(&t, "child-user", &bot, ThreadKind::User, &bot_card);
    send(&t, &child, "child-start", "child work", InputMode::Followup).await;
    eventually("child, sibling, unrelated running", || {
        running(&t, &child) && running(&t, &sibling) && running(&t, &unrelated)
    })
    .await;
    let child_run = active(&t, &child).unwrap();
    let me_child = caller(&t, &child).await;

    let gc_async = async_child(&t, &me_child, "gc-async").await;
    let host = t.host.clone();
    let me_child_wait = me_child.clone();
    let wait_call = tokio::spawn(async move {
        host.mcp()
            .thread_start(
                &me_child_wait,
                ThreadStartMcpInput {
                    capabilities: None,
                    task: "gc-wait".into(),
                    mode: Some(StartMode::Wait),
                    ..thread_start_input("")
                },
            )
            .await
    });
    eventually("wait grandchild created", || {
        t.host
            .store()
            .cards()
            .iter()
            .any(|c| c.parent.as_ref().is_some_and(|p| p.thread_id == child) && c.id != gc_async)
    })
    .await;
    let gc_wait = t
        .host
        .store()
        .cards()
        .into_iter()
        .find(|c| c.parent.as_ref().is_some_and(|p| p.thread_id == child) && c.id != gc_async)
        .unwrap()
        .id;
    eventually("both grandchildren running", || {
        running(&t, &gc_async) && running(&t, &gc_wait)
    })
    .await;

    // Queue follow-ups on the child and both grandchildren; none may start after stop_agents.
    send(&t, &child, "child-q", "child queued", InputMode::Followup).await;
    send(
        &t,
        &gc_async,
        "gca-q",
        "gc async queued",
        InputMode::Followup,
    )
    .await;
    send(&t, &gc_wait, "gcw-q", "gc wait queued", InputMode::Followup).await;

    let value = stop_agents(
        &t,
        "stop-child",
        &bot,
        vec![StopAgentTarget::Thread {
            thread_id: child.clone(),
            expected_run_id: child_run.clone(),
        }],
    )
    .await
    .unwrap();
    assert_eq!(
        statuses(&value),
        vec![(StopAgentStatus::Stopped, Some(child_run.clone()))]
    );
    eventually("child and both grandchildren stopped", || {
        !running(&t, &child) && !running(&t, &gc_wait) && !running(&t, &gc_async)
    })
    .await;

    let released = wait_call.await.unwrap();
    assert!(
        matches!(&released, SurfaceResult::Ok { value, .. } if value["released"] == "cancelled"),
        "{released:?}"
    );
    tokio::time::sleep(Duration::from_millis(250)).await;
    assert_eq!(turns(&t, &child).len(), 1, "child queue must be held");
    assert_eq!(
        turns(&t, &gc_async).len(),
        1,
        "async grandchild queue must be held"
    );
    assert_eq!(
        turns(&t, &gc_wait).len(),
        1,
        "wait grandchild queue must be held"
    );
    assert!(running(&t, &bot), "parent bot stays running");
    assert!(running(&t, &sibling), "sibling child keeps running");
    assert!(running(&t, &unrelated), "unrelated thread keeps running");
}

#[tokio::test]
async fn stop_agents_mismatched_run_id_leaves_child_and_grandchildren_running() {
    let t = setup_many_runs(8).await;
    t.fake.without_steering();
    let bot = main_bot(&t);
    send(&t, &bot, "bot-start", "parent work", InputMode::Followup).await;
    eventually("bot running", || running(&t, &bot)).await;
    let bot_card = t.host.store().card(&bot).unwrap();

    let child = create_child_with_parent(&t, "child-fenced", &bot, ThreadKind::User, &bot_card);
    send(&t, &child, "child-start", "child work", InputMode::Followup).await;
    eventually("child running", || running(&t, &child)).await;
    let me_child = caller(&t, &child).await;

    let gc_async = async_child(&t, &me_child, "gc-async").await;
    let host = t.host.clone();
    let me_child_wait = me_child.clone();
    let _wait_call = tokio::spawn(async move {
        host.mcp()
            .thread_start(
                &me_child_wait,
                ThreadStartMcpInput {
                    capabilities: None,
                    task: "gc-wait".into(),
                    mode: Some(StartMode::Wait),
                    ..thread_start_input("")
                },
            )
            .await
    });
    eventually("wait grandchild created", || {
        t.host
            .store()
            .cards()
            .iter()
            .any(|c| c.parent.as_ref().is_some_and(|p| p.thread_id == child) && c.id != gc_async)
    })
    .await;
    let gc_wait = t
        .host
        .store()
        .cards()
        .into_iter()
        .find(|c| c.parent.as_ref().is_some_and(|p| p.thread_id == child) && c.id != gc_async)
        .unwrap()
        .id;
    eventually("both grandchildren running", || {
        running(&t, &gc_async) && running(&t, &gc_wait)
    })
    .await;
    send(
        &t,
        &gc_async,
        "gca-q",
        "gc async follow-up",
        InputMode::Followup,
    )
    .await;

    let value = stop_agents(
        &t,
        "stop-stale",
        &bot,
        vec![StopAgentTarget::Thread {
            thread_id: child.clone(),
            expected_run_id: RunId::new("run_stale"),
        }],
    )
    .await
    .unwrap();
    assert_eq!(statuses(&value), vec![(StopAgentStatus::NotRunning, None)]);

    tokio::time::sleep(Duration::from_millis(150)).await;
    assert!(running(&t, &child), "fenced mismatch must not stop child");
    assert!(
        running(&t, &gc_wait),
        "fenced mismatch must not stop wait grandchild"
    );
    assert!(
        running(&t, &gc_async),
        "fenced mismatch must not stop async grandchild"
    );

    t.fake.finish_turn(&gc_async, "done");
    eventually("unheld grandchild runs queued follow-up", || {
        turns(&t, &gc_async).len() == 2
    })
    .await;
}

#[tokio::test]
async fn stop_agents_stops_deep_descendants_and_survives_parent_cycle() {
    let t = setup_many_runs(8).await;
    t.fake.without_steering();
    let bot = main_bot(&t);
    send(&t, &bot, "bot-start", "parent work", InputMode::Followup).await;
    eventually("bot running", || running(&t, &bot)).await;
    let bot_card = t.host.store().card(&bot).unwrap();
    let me_bot = caller(&t, &bot).await;

    // Depth > 2 chain plus an active depth-3 node under an idle depth-2 node.
    let child = async_child(&t, &me_bot, "child-worker").await;
    eventually("child running", || running(&t, &child)).await;
    let child_run = active(&t, &child).unwrap();

    let gc_active =
        create_child_with_parent(&t, "gc-active", &child, ThreadKind::Worker, &bot_card);
    let ggc_active =
        create_child_with_parent(&t, "ggc-active", &gc_active, ThreadKind::Worker, &bot_card);
    let idle_gc = create_child_with_parent(&t, "gc-idle", &child, ThreadKind::Worker, &bot_card);
    let ggc_under_idle = create_child_with_parent(
        &t,
        "ggc-under-idle",
        &idle_gc,
        ThreadKind::Worker,
        &bot_card,
    );
    let unrelated = start_user_thread(&t, "unrelated-deep", Some("keep going")).await;

    send(&t, &gc_active, "gca-start", "gc work", InputMode::Followup).await;
    send(
        &t,
        &ggc_active,
        "ggca-start",
        "ggc work",
        InputMode::Followup,
    )
    .await;
    send(
        &t,
        &ggc_under_idle,
        "ggci-start",
        "ggc under idle work",
        InputMode::Followup,
    )
    .await;
    eventually("deep descendants running", || {
        running(&t, &gc_active)
            && running(&t, &ggc_active)
            && running(&t, &ggc_under_idle)
            && running(&t, &unrelated)
    })
    .await;

    let value = stop_agents(
        &t,
        "stop-deep",
        &bot,
        vec![StopAgentTarget::Thread {
            thread_id: child.clone(),
            expected_run_id: child_run.clone(),
        }],
    )
    .await
    .unwrap();
    assert_eq!(
        statuses(&value),
        vec![(StopAgentStatus::Stopped, Some(child_run))]
    );
    eventually("deep descendants stopped", || {
        !running(&t, &child)
            && !running(&t, &gc_active)
            && !running(&t, &ggc_active)
            && !running(&t, &ggc_under_idle)
    })
    .await;
    assert!(running(&t, &unrelated), "unrelated thread keeps running");

    // Store-level parent cycle: cyc_parent <-> cyc_child must terminate and not stop cyc_parent.
    let cyc_parent = ThreadId::new("cyc-parent");
    let cyc_child =
        create_child_with_parent(&t, "cyc-child", &cyc_parent, ThreadKind::Worker, &bot_card);
    let _ = create_child_with_parent(
        &t,
        cyc_parent.as_str(),
        &cyc_child,
        ThreadKind::User,
        &bot_card,
    );
    send(&t, &cyc_parent, "cp-start", "p work", InputMode::Followup).await;
    send(&t, &cyc_child, "cc-start", "c work", InputMode::Followup).await;
    eventually("cycle pair running", || {
        running(&t, &cyc_parent) && running(&t, &cyc_child)
    })
    .await;
    let cyc_run = active(&t, &cyc_child).unwrap();

    let cycle_stop = tokio::time::timeout(
        Duration::from_secs(5),
        stop_agents(
            &t,
            "stop-cycle",
            &cyc_parent,
            vec![StopAgentTarget::Thread {
                thread_id: cyc_child.clone(),
                expected_run_id: cyc_run.clone(),
            }],
        ),
    )
    .await
    .expect("cycle guard must terminate promptly")
    .unwrap();
    assert_eq!(
        statuses(&cycle_stop),
        vec![(StopAgentStatus::Stopped, Some(cyc_run))]
    );
    eventually("cycle child stopped while cycle parent stays alive", || {
        !running(&t, &cyc_child) && running(&t, &cyc_parent)
    })
    .await;
}

/// Nested wait-mode descendants (`bot -> child -> wait_grandchild -> wait_great_grandchild`) must
/// propagate `hold = true` atomically at every level so no queued follow-up on a deeper wait
/// descendant can auto-start before the BFS sweep arrives, and cascaded descendants are not marked
/// `StoppedBy::Person`.
#[tokio::test]
async fn stop_agents_propagates_hold_atomically_through_nested_wait_descendants() {
    let t = setup_many_runs(8).await;
    t.fake.without_steering();
    let bot = main_bot(&t);
    send(&t, &bot, "nw-1", "work", InputMode::Followup).await;
    eventually("bot running", || running(&t, &bot)).await;
    let bot_card = t.host.store().card(&bot).unwrap();
    let child = create_child_with_parent(&t, "child-nested", &bot, ThreadKind::User, &bot_card);
    send(&t, &child, "nw-child", "child work", InputMode::Followup).await;
    eventually("child running", || {
        running(&t, &child) && active(&t, &child).is_some()
    })
    .await;
    let child_run = active(&t, &child).unwrap();

    // child spawns wait_grandchild (User kind via continue_from so it can itself hold a wait child)
    // in wait mode.
    let wait_gc = create_child_with_parent(
        &t,
        "wait-grandchild-user",
        &child,
        ThreadKind::User,
        &bot_card,
    );
    let child_caller = caller(&t, &child).await;
    let host_gc = t.host.clone();
    let wait_gc_id = wait_gc.clone();
    let gc_wait = tokio::spawn(async move {
        host_gc
            .mcp()
            .thread_start(
                &child_caller,
                ThreadStartMcpInput {
                    capabilities: None,
                    task: "wait-grandchild".into(),
                    mode: Some(StartMode::Wait),
                    role: Some(goat2_contracts::ThreadStartMcpRole::Review),
                    continue_from: Some(
                        goat2_contracts::ProjectText::parse(wait_gc_id.as_str()).unwrap(),
                    ),
                    ..thread_start_input("")
                },
            )
            .await
    });
    eventually("wait_gc running", || {
        running(&t, &wait_gc) && active(&t, &wait_gc).is_some()
    })
    .await;

    // wait_grandchild spawns wait_great_grandchild in wait mode.
    let gc_caller = caller(&t, &wait_gc).await;
    let host_ggc = t.host.clone();
    let ggc_wait = tokio::spawn(async move {
        host_ggc
            .mcp()
            .thread_start(
                &gc_caller,
                ThreadStartMcpInput {
                    capabilities: None,
                    task: "wait-great-grandchild".into(),
                    mode: Some(StartMode::Wait),
                    ..thread_start_input("")
                },
            )
            .await
    });
    eventually("wait great-grandchild created", || {
        t.host
            .store()
            .cards()
            .iter()
            .any(|c| c.parent.as_ref().is_some_and(|p| p.thread_id == wait_gc))
    })
    .await;
    let wait_ggc = t
        .host
        .store()
        .cards()
        .into_iter()
        .find(|c| c.parent.as_ref().is_some_and(|p| p.thread_id == wait_gc))
        .unwrap()
        .id;
    eventually("wait_ggc running", || {
        running(&t, &wait_ggc) && active(&t, &wait_ggc).is_some()
    })
    .await;

    // Queue follow-ups on every level (child, wait_gc, wait_ggc) so any missing hold auto-starts.
    send(&t, &child, "nw-q-c", "queued child", InputMode::Followup).await;
    send(&t, &wait_gc, "nw-q-gc", "queued gc", InputMode::Followup).await;
    send(&t, &wait_ggc, "nw-q-ggc", "queued ggc", InputMode::Followup).await;

    let value = stop_agents(
        &t,
        "stop-nested-wait",
        &bot,
        vec![StopAgentTarget::Thread {
            thread_id: child.clone(),
            expected_run_id: child_run.clone(),
        }],
    )
    .await
    .unwrap();
    assert_eq!(
        statuses(&value),
        vec![(StopAgentStatus::Stopped, Some(child_run))]
    );
    eventually("all nested wait levels stopped", || {
        !running(&t, &child) && !running(&t, &wait_gc) && !running(&t, &wait_ggc)
    })
    .await;
    let _ = tokio::time::timeout(WAIT, gc_wait).await;
    let _ = tokio::time::timeout(WAIT, ggc_wait).await;

    // Give any unheld queue time to auto-start: none may start a second turn.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(turns(&t, &child).len(), 1, "child queue held");
    assert_eq!(turns(&t, &wait_gc).len(), 1, "wait_gc queue held");
    assert_eq!(turns(&t, &wait_ggc).len(), 1, "wait_ggc queue held");
    assert_eq!(active(&t, &wait_gc), None);
    assert_eq!(active(&t, &wait_ggc), None);

    // Cascaded descendants are not marked `StoppedBy::Person`.
    for id in [&wait_gc, &wait_ggc] {
        let last_finish = run_finishes(&t, id).pop().expect("finished run");
        assert_eq!(last_finish.stopped_by, None);
    }
}

/// Real-host proof for idle-parent background Stop: even after the parent finishes its own run and
/// becomes idle, `stop_agents` stops its active async child and active grandchild and holds both
/// queues.
#[tokio::test]
async fn stop_agents_stops_async_child_and_grandchildren_when_parent_is_idle() {
    let t = setup_many_runs(8).await;
    t.fake.without_steering();
    let bot = main_bot(&t);
    send(&t, &bot, "idle-bot-1", "launch work", InputMode::Followup).await;
    eventually("bot running", || running(&t, &bot)).await;
    let bot_card = t.host.store().card(&bot).unwrap();
    let child =
        create_child_with_parent(&t, "idle-parent-child", &bot, ThreadKind::User, &bot_card);
    send(
        &t,
        &child,
        "idle-child-1",
        "child work",
        InputMode::Followup,
    )
    .await;
    eventually("child running", || {
        running(&t, &child) && active(&t, &child).is_some()
    })
    .await;
    let child_run = active(&t, &child).unwrap();
    let child_caller = caller(&t, &child).await;
    let grandchild = async_child(&t, &child_caller, "idle-parent-grandchild").await;

    // Finish the parent's run so the parent is now idle while child + grandchild keep running.
    t.fake.finish_turn(&bot, "bot done");
    eventually("parent idle while child and grandchild run", || {
        !running(&t, &bot) && running(&t, &child) && running(&t, &grandchild)
    })
    .await;

    send(
        &t,
        &child,
        "idle-child-q",
        "queued child",
        InputMode::Followup,
    )
    .await;
    send(
        &t,
        &grandchild,
        "idle-gc-q",
        "queued grandchild",
        InputMode::Followup,
    )
    .await;

    let value = stop_agents(
        &t,
        "stop-idle-parent-child",
        &bot,
        vec![StopAgentTarget::Thread {
            thread_id: child.clone(),
            expected_run_id: child_run.clone(),
        }],
    )
    .await
    .unwrap();
    assert_eq!(
        statuses(&value),
        vec![(StopAgentStatus::Stopped, Some(child_run))]
    );
    eventually("child and grandchild stopped under idle parent", || {
        !running(&t, &child) && !running(&t, &grandchild)
    })
    .await;
    tokio::time::sleep(Duration::from_millis(250)).await;
    assert_eq!(turns(&t, &child).len(), 1, "child queue must be held");
    assert_eq!(
        turns(&t, &grandchild).len(),
        1,
        "grandchild queue must be held"
    );
}
