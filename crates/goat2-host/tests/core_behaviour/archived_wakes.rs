//! #7240: a report, wake or queued agent message never starts a run on an archived thread. It is kept
//! in the held queue, so unarchiving shows it and the person decides when it runs.

use super::*;
use goat2_contracts::InputAccepted;

fn inputs(t: &T, id: &ThreadId, key_prefix: &str) -> Vec<InputAccepted> {
    events(t, id)
        .into_iter()
        .filter_map(|e| match e {
            LogEvent::InputAccepted(a) if a.client_request_id.starts_with(key_prefix) => Some(a),
            _ => None,
        })
        .collect()
}

async fn archive(t: &T, id: &ThreadId, archived: bool) {
    t.host
        .command(ClientFrame::ArchiveThread {
            req_id: format!("r-{id}-{archived}"),
            client_request_id: format!("arch-{id}-{archived}"),
            thread_id: id.clone(),
            archived,
            machine: None,
        })
        .await
        .unwrap();
}

async fn start_child(t: &T, parent: &ThreadId) -> ThreadId {
    let me = caller(t, parent).await;
    let input = ThreadStartMcpInput {
        capabilities: None,
        task: "child task".into(),
        mode: Some(StartMode::Async),
        ..thread_start_input("")
    };
    let SurfaceResult::Ok { value, .. } = t.host.mcp().thread_start(&me, input).await else {
        panic!("child not started")
    };
    ThreadId::new(value["started"]["childThreadId"].as_str().unwrap())
}

async fn launch(t: &T, launcher: &ThreadId, key: &str) -> ThreadId {
    let me = caller(t, launcher).await;
    let args = serde_json::from_value(serde_json::json!({
        "title": key, "cwd": "/tmp", "scratch": true, "message": "work",
        "notifyOnCompletion": true, "clientRequestId": key,
    }))
    .unwrap();
    let SurfaceResult::Ok { value, .. } = t.host.mcp().thread_launch(&me, args).await else {
        panic!("launch refused")
    };
    ThreadId::new(value["threadId"].as_str().unwrap())
}

/// Ends the running turn and waits until the thread is idle.
async fn finish(t: &T, id: &ThreadId) {
    eventually("turn active", || t.fake.active_turn(id).is_some()).await;
    let ended = count(t, id, "run.finished");
    assert!(t.fake.finish_turn(id, "done"));
    eventually("turn ended", || {
        count(t, id, "run.finished") > ended && !running(t, id)
    })
    .await;
}

/// Waits until the archived thread keeps what arrived (or, before the fix, runs it).
async fn kept(t: &T, id: &ThreadId, runs: usize) {
    eventually("the wake is kept or runs", || {
        t.host.is_queue_held(id) || count(t, id, "run.started") > runs
    })
    .await;
    assert_eq!(
        count(t, id, "run.started"),
        runs,
        "a wake started a run on the archived thread {id}"
    );
}

#[tokio::test]
async fn a_child_report_is_kept_on_an_archived_parent_and_shown_after_unarchive() {
    let t = setup(manual()).await;
    let parent = start_user_thread(&t, "aw-parent", Some("go")).await;
    eventually("parent running", || running(&t, &parent)).await;
    let child = start_child(&t, &parent).await;
    finish(&t, &parent).await;
    archive(&t, &parent, true).await;

    finish(&t, &child).await;
    eventually("report logged", || {
        count(&t, &parent, "child.reported") == 1 && inputs(&t, &parent, "child:").len() == 1
    })
    .await;
    kept(&t, &parent, 1).await;
    assert!(!inputs(&t, &parent, "child:")[0].starts_run);
    // The kept report is not work: it does not hold an automatic update back.
    eventually("not busy", || t.host.busy_threads() == 0).await;

    archive(&t, &parent, false).await;
    let queued = t.host.store().fold(&parent).unwrap().queued_inputs;
    assert_eq!(queued.len(), 1, "unarchiving shows the pending report");
    assert!(
        t.host.is_queue_held(&parent),
        "and starts nothing by itself"
    );
    assert_eq!(count(&t, &parent, "run.started"), 1);

    // The person's next message lets the kept report run too.
    send(
        &t,
        &parent,
        "aw-resume",
        "what came in?",
        InputMode::Followup,
    )
    .await;
    eventually("report delivered", || turns(&t, &parent).len() == 2).await;
    assert_eq!(turns(&t, &parent)[1], vec![queued[0].input_id.to_string()]);
}

#[tokio::test]
async fn a_launched_threads_run_end_never_wakes_an_archived_launcher_or_its_own_launcher() {
    let t = setup(manual()).await;
    let top = start_user_thread(&t, "aw-top", Some("go")).await;
    eventually("top running", || running(&t, &top)).await;
    let coordinator = launch(&t, &top, "aw-coordinator").await;
    finish(&t, &top).await;
    eventually("coordinator running", || running(&t, &coordinator)).await;
    let worker = launch(&t, &coordinator, "aw-worker").await;
    finish(&t, &coordinator).await;
    archive(&t, &top, true).await;
    archive(&t, &coordinator, true).await;

    finish(&t, &worker).await;
    kept(&t, &coordinator, 1).await;
    assert_eq!(
        inputs(&t, &coordinator, "").len(),
        2,
        "the run end is logged"
    );
    assert_eq!(count(&t, &top, "run.started"), 1, "the wake cascaded up");
}

/// Every host wake goes through one mailbox message (`Msg::Wake`: a background wait, a
/// `process.run` end, a failed child preparation, a lost result found at restart).
#[tokio::test]
async fn a_host_wake_is_kept_on_an_archived_thread() {
    let t = setup(manual()).await;
    let id = start_user_thread(&t, "aw-host", Some("go")).await;
    eventually("running", || running(&t, &id)).await;
    finish(&t, &id).await;
    archive(&t, &id, true).await;
    t.host
        .wake_wait_completion(&id, &id, serde_json::json!({"status": "completed"}))
        .await;
    assert_eq!(inputs(&t, &id, "background-wait:").len(), 1);
    kept(&t, &id, 1).await;
}

/// What an agent queued behind a running turn does not start once the thread is archived.
#[tokio::test]
async fn an_agents_queued_followup_does_not_start_after_the_thread_was_archived() {
    let t = setup(manual()).await;
    let target = start_user_thread(&t, "aw-queued", Some("go")).await;
    eventually("target running", || running(&t, &target)).await;
    let sender = start_user_thread(&t, "aw-sender", Some("go")).await;
    eventually("sender running", || running(&t, &sender)).await;
    let me = caller(&t, &sender).await;
    let args = serde_json::from_value(serde_json::json!({
        "threadId": target, "text": "then this", "mode": "followup", "clientRequestId": "aw-then",
    }))
    .unwrap();
    let sent = t.host.mcp().thread_send(&me, args).await;
    assert!(matches!(sent, SurfaceResult::Ok { .. }), "{sent:?}");
    archive(&t, &target, true).await;
    finish(&t, &target).await;
    kept(&t, &target, 1).await;
    assert_eq!(
        t.host.store().fold(&target).unwrap().queued_inputs.len(),
        1,
        "the message stays queued"
    );
}

/// A person can still write in an archived thread: their message runs, the kept report does not.
#[tokio::test]
async fn a_persons_own_message_still_runs_on_an_archived_thread() {
    let t = setup(manual()).await;
    let id = start_user_thread(&t, "aw-person", Some("go")).await;
    eventually("running", || running(&t, &id)).await;
    finish(&t, &id).await;
    archive(&t, &id, true).await;
    t.host
        .wake_wait_completion(&id, &id, serde_json::json!({"status": "completed"}))
        .await;
    kept(&t, &id, 1).await;
    let mine = send(&t, &id, "aw-mine", "hello", InputMode::Followup).await;
    eventually("the person's run", || turns(&t, &id).len() == 2).await;
    assert_eq!(turns(&t, &id)[1], vec![mine.input_id.unwrap().to_string()]);
    finish(&t, &id).await;
    kept(&t, &id, 2).await;
}

/// The queue of an archived thread stays closed for Resume; unarchiving opens it.
#[tokio::test]
async fn resume_is_refused_while_archived_and_runs_the_kept_report_after() {
    let t = setup(manual()).await;
    let id = start_user_thread(&t, "aw-res", Some("go")).await;
    eventually("running", || running(&t, &id)).await;
    finish(&t, &id).await;
    archive(&t, &id, true).await;
    t.host
        .wake_wait_completion(&id, &id, serde_json::json!({"status": "completed"}))
        .await;
    kept(&t, &id, 1).await;
    let resume = |key: &str| ClientFrame::ResumeQueue {
        machine: None,
        req_id: format!("r-{key}"),
        client_request_id: key.into(),
        thread_id: id.clone(),
        expected_queue_revision: None,
    };
    let refused = t.host.command(resume("aw-res-1")).await.unwrap_err();
    assert!(refused.message.contains("archived"), "{refused:?}");
    assert_eq!(count(&t, &id, "run.started"), 1);
    archive(&t, &id, false).await;
    t.host.command(resume("aw-res-2")).await.unwrap();
    eventually("the kept wake runs", || turns(&t, &id).len() == 2).await;
}

/// The restart settles a child that was running: its result is kept on the archived parent too.
#[tokio::test]
async fn a_restart_never_wakes_an_archived_parent() {
    let dir = tempfile::tempdir().unwrap();
    let t = open_at(dir.path(), None, FakeEngine::new(manual()), 1).await;
    let parent = start_user_thread(&t, "aw-boot", Some("go")).await;
    eventually("parent running", || running(&t, &parent)).await;
    let child = start_child(&t, &parent).await;
    finish(&t, &parent).await;
    eventually("child running", || running(&t, &child)).await;
    archive(&t, &parent, true).await;
    t.host.shutdown().await;
    drop(t);

    let t = open_at(dir.path(), None, FakeEngine::new(manual()), 2).await;
    eventually("restart result logged", || {
        count(&t, &parent, "child.reported") == 1
    })
    .await;
    kept(&t, &parent, 1).await;
    t.host.shutdown().await;
}

/// Archiving a thread in the middle does not keep its finished work from the launcher above it.
#[tokio::test]
async fn an_archived_threads_kept_reports_do_not_hold_back_its_own_result() {
    let t = setup(manual()).await;
    let top = start_user_thread(&t, "am-top", Some("go")).await;
    eventually("top running", || running(&t, &top)).await;
    let middle = launch(&t, &top, "am-middle").await;
    eventually("middle running", || running(&t, &middle)).await;
    let worker = launch(&t, &middle, "am-worker").await;
    eventually("worker running", || running(&t, &worker)).await;
    finish(&t, &top).await;
    finish(&t, &middle).await;
    archive(&t, &middle, true).await;
    finish(&t, &worker).await;
    kept(&t, &middle, 1).await;
    eventually("the middle's result reaches the top", || {
        turns(&t, &top).len() == 2
    })
    .await;
}

/// Resume and Send now start the person's own message; the kept wake beside it stays.
#[tokio::test]
async fn a_persons_queued_message_can_still_be_started_while_archived() {
    let t = setup(manual()).await;
    for how in ["resume", "now"] {
        let id = start_user_thread(&t, &format!("aq-{how}"), Some("go")).await;
        eventually("running", || running(&t, &id)).await;
        let mine = send(
            &t,
            &id,
            &format!("aq-mine-{how}"),
            "next",
            InputMode::Followup,
        )
        .await;
        let mine = mine.input_id.unwrap();
        assert!(t.host.send(
            &id,
            goat2_host::core::actor::Msg::Stop {
                hold: true,
                fence: None,
                reply: None
            }
        ));
        eventually("stopped", || !running(&t, &id) && t.host.is_queue_held(&id)).await;
        archive(&t, &id, true).await;
        t.host
            .wake_wait_completion(&id, &id, serde_json::json!({"status": "completed"}))
            .await;
        if how == "resume" {
            t.host
                .command(ClientFrame::ResumeQueue {
                    machine: None,
                    req_id: "r-aq".into(),
                    client_request_id: "aq-resume-queue".into(),
                    thread_id: id.clone(),
                    expected_queue_revision: None,
                })
                .await
                .unwrap();
        } else {
            let (reply, _answer) = tokio::sync::oneshot::channel();
            let start = goat2_host::core::actor::Msg::StartQueued(mine.clone(), reply);
            assert!(t.host.send(&id, start));
        }
        eventually("the person's message runs", || turns(&t, &id).len() == 2).await;
        assert_eq!(turns(&t, &id)[1], vec![mine.to_string()]);
        finish(&t, &id).await;
        kept(&t, &id, 2).await;
    }
}

/// A person's answer to the agent's question goes on in an archived thread, as their message does.
#[tokio::test]
async fn a_persons_answer_still_runs_on_an_archived_thread() {
    let t = setup(manual()).await;
    let id = start_user_thread(&t, "aa-ask", Some("go")).await;
    eventually("running", || running(&t, &id)).await;
    let me = caller(&t, &id).await;
    let ask = serde_json::json!({"kind": "question", "summary": "Which branch?"});
    let asked = t
        .host
        .mcp()
        .request_ask(&me, serde_json::from_value(ask).unwrap());
    assert!(matches!(asked.await, SurfaceResult::NeedsHuman { .. }));
    finish(&t, &id).await;
    archive(&t, &id, true).await;
    // A report kept beside the question must not hold back the answer.
    t.host
        .wake_wait_completion(&id, &id, serde_json::json!({"status": "completed"}))
        .await;
    kept(&t, &id, 1).await;
    let open = t.host.store().fold(&id).unwrap().open_requests;
    t.host
        .command(ClientFrame::ResolveRequest {
            machine: None,
            req_id: "r-aa".into(),
            client_request_id: "aa-answer".into(),
            thread_id: id.clone(),
            request_id: open[0].request_id.clone(),
            outcome: RequestOutcome::Answered,
            text: Some("main".into()),
            answers: None,
            option_id: None,
        })
        .await
        .unwrap();
    eventually("the answer runs", || turns(&t, &id).len() == 2).await;
    let answer = &inputs(&t, &id, "answer:")[0];
    assert_eq!(turns(&t, &id)[1], vec![answer.input_id.to_string()]);
    assert!(
        answer.created_by.is_none(),
        "clients read it as a host note"
    );
    finish(&t, &id).await;
    kept(&t, &id, 2).await;
}

/// An agent cannot start what a person left queued in a child the person then archived.
#[tokio::test]
async fn an_agent_cannot_start_the_queue_of_its_archived_child() {
    let t = setup(manual()).await;
    let parent = start_user_thread(&t, "ax-parent", Some("go")).await;
    eventually("parent running", || running(&t, &parent)).await;
    let child = start_child(&t, &parent).await;
    eventually("child running", || running(&t, &child)).await;
    let mine = send(&t, &child, "ax-mine", "next", InputMode::Followup).await;
    let mine = mine.input_id.unwrap();
    assert!(t.host.send(
        &child,
        goat2_host::core::actor::Msg::Stop {
            hold: true,
            fence: None,
            reply: None
        }
    ));
    eventually("stopped", || {
        !running(&t, &child) && t.host.is_queue_held(&child)
    })
    .await;
    archive(&t, &child, true).await;
    let me = caller(&t, &parent).await;
    let mcp = t.host.mcp();
    let start = serde_json::json!({"threadId": child, "queuedRunId": mine});
    let start = serde_json::from_value(start).unwrap();
    // What queue.resume runs once the caller is checked, here and for another machine.
    let resume = serde_json::json!({"threadId": child, "clientRequestId": "ax-resume"});
    let resume = goat2_host_ports::remote_symmetry::RemoteQueueCall::Resume(
        serde_json::from_value(resume).unwrap(),
    );
    let card = t.host.store().card(&child).unwrap();
    let key = |k: &str| k.to_owned();
    for answer in [
        mcp.queued_run_start(&me, start).await,
        goat2_host::core::queue_ops::queue_effect(&t.host, &card, resume, &key).await,
    ] {
        let SurfaceResult::Error { error } = answer else {
            panic!("an agent started an archived thread's queue: {answer:?}")
        };
        assert_eq!(error.reason, "not_allowed");
    }
    assert_eq!(count(&t, &child, "run.started"), 1);
}
