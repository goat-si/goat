//! Lane mcp-parity-t3 S1 (docs/lanes/MCP-T3.md section 1): any thread on this host reads, checks the
//! status of, waits on and diffs any local thread, as GOAT 1 does (OrchestratorMcpService.ts:705-735,
//! :3513-3514, :3578-3590 @7514fe58d14). Waiting on a thread the caller does not own only observes it: it
//! never takes the owner's wake and never joins the caller's stop cascade. Writes stay with the owner.

use super::*;
use goat2_host::api::{
    ThreadInterruptArgs, ThreadReadArgs, ThreadStatusArgs, ThreadTurnDiffArgs, ThreadWaitArgs,
};

fn read_args(id: &ThreadId) -> ThreadReadArgs {
    ThreadReadArgs {
        thread_id: id.clone(),
        host: None,
        before: None,
        limit: None,
        view: None,
        tail: None,
        after_position: None,
        run_limit: None,
        max_chars_per_item: None,
    }
}

fn wait_args(id: &ThreadId, timeout_ms: u64) -> ThreadWaitArgs {
    ThreadWaitArgs {
        thread_id: id.clone(),
        timeout_ms: Some(timeout_ms),
        host: None,
        run_id: None,
        until_delegated_work_settled: None,
        after_seq: None,
        input_id: None,
        return_reply: None,
    }
}

fn status_args(id: &ThreadId) -> ThreadStatusArgs {
    ThreadStatusArgs {
        thread_id: id.clone(),
        host: None,
    }
}

fn reason(result: &SurfaceResult) -> Option<&str> {
    match result {
        SurfaceResult::Error { error } => Some(error.reason.as_str()),
        _ => None,
    }
}

fn value(result: &SurfaceResult) -> &serde_json::Value {
    match result {
        SurfaceResult::Ok { value, .. } => value,
        other => panic!("not ok: {other:?}"),
    }
}

async fn start_child(t: &T, parent: &Caller, task: &str) -> ThreadId {
    let started = t
        .host
        .mcp()
        .thread_start(
            parent,
            ThreadStartMcpInput {
                capabilities: None,
                task: task.into(),
                ..thread_start_input("")
            },
        )
        .await;
    child_id(&started)
}

#[tokio::test]
async fn a_thread_reads_an_unrelated_local_thread_but_cannot_write_to_it() {
    let t = setup(manual()).await;
    let a = start_user_thread(&t, "xt-a", Some("hi a")).await;
    let b = start_user_thread(&t, "xt-b", Some("hi b")).await;
    eventually("a running", || running(&t, &a)).await;
    eventually("b running", || running(&t, &b)).await;
    let me = caller(&t, &a).await;

    let read = t.host.mcp().thread_read(&me, read_args(&b)).await;
    assert_eq!(value(&read)["card"]["threadId"], b.as_str(), "{read:?}");
    let summary = t
        .host
        .mcp()
        .thread_read(
            &me,
            ThreadReadArgs {
                view: Some("summary".into()),
                ..read_args(&b)
            },
        )
        .await;
    assert_eq!(
        value(&summary)["summaryDigest"]["running"],
        true,
        "{summary:?}"
    );
    let status = t.host.mcp().thread_status(&me, status_args(&b)).await;
    assert!(matches!(status, SurfaceResult::Ok { .. }), "{status:?}");
    let idle_wait = t.host.mcp().thread_wait(&me, wait_args(&b, 20)).await;
    assert_eq!(value(&idle_wait)["released"], "timeout", "{idle_wait:?}");
    let diff = t
        .host
        .mcp()
        .thread_turn_diff(
            &me,
            ThreadTurnDiffArgs {
                host: None,
                thread_id: b.clone(),
                from_turn_count: 0,
                to_turn_count: 0,
                ignore_whitespace: None,
            },
        )
        .await;
    assert_ne!(reason(&diff), Some("not_your_child"), "{diff:?}");

    // A worker child of A reads B the same way.
    let kid = start_child(&t, &me, "look around").await;
    eventually("kid running", || running(&t, &kid)).await;
    let kid_caller = caller(&t, &kid).await;
    let kid_read = t.host.mcp().thread_read(&kid_caller, read_args(&b)).await;
    assert_eq!(
        value(&kid_read)["card"]["threadId"],
        b.as_str(),
        "{kid_read:?}"
    );
    let kid_status = t
        .host
        .mcp()
        .thread_status(&kid_caller, status_args(&b))
        .await;
    assert!(
        matches!(kid_status, SurfaceResult::Ok { .. }),
        "{kid_status:?}"
    );

    // Interrupting someone else's thread stays with its owner.
    let run = t.host.store().fold(&b).unwrap().active_run_id.unwrap();
    let interrupt = t
        .host
        .mcp()
        .thread_interrupt(
            &me,
            ThreadInterruptArgs {
                thread_id: b.clone(),
                host: None,
                run_id: Some(run),
                reason: None,
                stop_cascade: false,
                client_request_id: "xt-interrupt".into(),
            },
        )
        .await;
    assert_eq!(reason(&interrupt), Some("not_your_child"), "{interrupt:?}");
    assert!(running(&t, &b));

    let missing = ThreadId::new("thr_missing");
    for result in [
        t.host.mcp().thread_read(&me, read_args(&missing)).await,
        t.host.mcp().thread_status(&me, status_args(&missing)).await,
        t.host.mcp().thread_wait(&me, wait_args(&missing, 10)).await,
    ] {
        assert_eq!(reason(&result), Some("thread_not_found"), "{result:?}");
    }
}

#[tokio::test]
async fn waiting_on_another_parents_child_leaves_the_parents_wake_alone() {
    let t = setup(manual()).await;
    let parent = start_user_thread(&t, "xt-parent", Some("go")).await;
    let other = start_user_thread(&t, "xt-other", Some("go")).await;
    eventually("parent running", || running(&t, &parent)).await;
    eventually("other running", || running(&t, &other)).await;
    let owner = caller(&t, &parent).await;
    let child = start_child(&t, &owner, "work").await;
    eventually("child running", || running(&t, &child)).await;
    let observer = caller(&t, &other).await;

    let host = t.host.clone();
    let (watcher, target) = (observer.clone(), child.clone());
    let waiting = tokio::spawn(async move {
        host.mcp()
            .thread_wait(&watcher, wait_args(&target, 20_000))
            .await
    });
    // The observer is either already watching or not yet; neither may change who gets the result.
    tokio::time::sleep(Duration::from_millis(50)).await;
    let wakes_before = count(&t, &parent, "input.accepted");
    t.fake.finish_turn(&child, "done");

    let observed = tokio::time::timeout(WAIT, waiting).await.unwrap().unwrap();
    let released = value(&observed)["released"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    assert!(
        released == "completed" || released == "idle",
        "{observed:?}"
    );
    eventually("parent records its child's result", || {
        count(&t, &parent, "child.reported") == 1
    })
    .await;
    eventually(
        "parent is woken by its own child, not robbed by the observer",
        || count(&t, &parent, "input.accepted") == wakes_before + 1,
    )
    .await;
}

#[tokio::test]
async fn stopping_an_observers_run_never_stops_the_thread_it_watched() {
    let t = setup(manual()).await;
    let watched = start_user_thread(&t, "xt-watched", Some("go")).await;
    let other = start_user_thread(&t, "xt-observer", Some("go")).await;
    eventually("watched running", || running(&t, &watched)).await;
    eventually("observer running", || running(&t, &other)).await;
    let observer = caller(&t, &other).await;

    let host = t.host.clone();
    let (watcher, target) = (observer.clone(), watched.clone());
    let waiting = tokio::spawn(async move {
        host.mcp()
            .thread_wait(&watcher, wait_args(&target, 3_000))
            .await
    });
    tokio::time::sleep(Duration::from_millis(50)).await;
    t.host
        .command(ClientFrame::StopThread {
            machine: None,
            req_id: "r-xt-stop".into(),
            client_request_id: "xt-stop".into(),
            thread_id: other.clone(),
            expected_run_id: None,
        })
        .await
        .unwrap();
    eventually("observer's run ended", || {
        count(&t, &other, "run.finished") == 1
    })
    .await;
    let _ = tokio::time::timeout(WAIT, waiting).await.unwrap().unwrap();
    assert!(running(&t, &watched), "the watched thread was stopped");
    assert_eq!(count(&t, &watched, "run.finished"), 0);
}

#[tokio::test]
async fn watching_a_thread_whose_run_has_not_started_yet_waits_for_that_run() {
    // A cold engine: the accepted input is queued for ~300 ms before its run starts.
    let t = setup(FakeScript {
        auto_finish: false,
        start_ms: 300,
        ..FakeScript::default()
    })
    .await;
    let a = start_user_thread(&t, "xt-cold-a", Some("go")).await;
    eventually("a running", || running(&t, &a)).await;
    let me = caller(&t, &a).await;
    let b = start_user_thread(&t, "xt-cold-b", Some("go")).await;
    let host = t.host.clone();
    let (watcher, target) = (me.clone(), b.clone());
    let waiting = tokio::spawn(async move {
        host.mcp()
            .thread_wait(&watcher, wait_args(&target, 20_000))
            .await
    });
    eventually("b running", || running(&t, &b)).await;
    let run = t.host.store().fold(&b).unwrap().active_run_id.unwrap();
    t.fake.finish_turn(&b, "done");
    let observed = tokio::time::timeout(WAIT, waiting).await.unwrap().unwrap();
    assert_eq!(value(&observed)["released"], "completed", "{observed:?}");
    assert_eq!(value(&observed)["runId"], run.as_str(), "{observed:?}");
}

#[tokio::test]
async fn a_child_waiting_for_its_parent_to_settle_never_waits_on_itself() {
    let t = setup(manual()).await;
    let parent = start_user_thread(&t, "xt-settle-parent", Some("go")).await;
    eventually("parent running", || running(&t, &parent)).await;
    let owner = caller(&t, &parent).await;
    let kid = start_child(&t, &owner, "work").await;
    eventually("kid running", || running(&t, &kid)).await;
    let kid_caller = caller(&t, &kid).await;
    let host = t.host.clone();
    let (watcher, target) = (kid_caller.clone(), parent.clone());
    let waiting = tokio::spawn(async move {
        let args = ThreadWaitArgs {
            until_delegated_work_settled: Some(true),
            ..wait_args(&target, 10_000)
        };
        host.mcp().thread_wait(&watcher, args).await
    });
    t.fake.finish_turn(&parent, "parent done");
    let settled = tokio::time::timeout(WAIT, waiting).await.unwrap().unwrap();
    assert_eq!(value(&settled)["delegatedWorkSettled"], true, "{settled:?}");
    assert!(running(&t, &kid));
}

/// A run's last line is published before its thread stops being busy, and the end of busy writes no
/// line. A wait that starts in between must still see it, not sleep until its deadline.
#[tokio::test]
async fn a_wait_ends_when_its_thread_goes_idle_with_no_further_line() {
    let t = setup(manual()).await;
    let a = start_user_thread(&t, "xt-quiet-a", Some("go")).await;
    eventually("a running", || running(&t, &a)).await;
    let me = caller(&t, &a).await;
    let b = start_user_thread(&t, "xt-quiet-b", Some("go")).await;
    eventually("b running", || running(&t, &b)).await;
    t.fake.finish_turn(&b, "done");
    let busy = || t.host.runtime_of(&b).is_some_and(|rt| rt.busy);
    eventually("b idle", || count(&t, &b, "run.finished") == 1 && !busy()).await;

    let run_end = wait_args(&b, 4_000);
    let reply = ThreadWaitArgs {
        return_reply: Some(true),
        ..wait_args(&b, 4_000)
    };
    for (args, field) in [(run_end, "released"), (reply, "outcome")] {
        t.host.runtime_update(&b, |rt| rt.busy = true);
        let (host, watcher) = (t.host.clone(), me.clone());
        let waiting = tokio::spawn(async move { host.mcp().thread_wait(&watcher, args).await });
        // discipline-allow: test-fixed-sleep lets the wait begin; if it begins later it finds the thread idle and still passes
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(!waiting.is_finished(), "the thread is still busy");
        t.host.runtime_update(&b, |rt| rt.busy = false);
        let observed = tokio::time::timeout(WAIT, waiting).await.unwrap().unwrap();
        assert_eq!(value(&observed)[field], "idle", "{observed:?}");
    }
}

#[tokio::test]
async fn a_watcher_gives_up_its_run_slot_so_the_watched_thread_can_start() {
    let t = setup_with(manual(), |o| o.max_runs = Some(1)).await;
    let a = start_user_thread(&t, "xt-slot-a", Some("go")).await;
    eventually("a running", || running(&t, &a)).await;
    let me = caller(&t, &a).await;
    // The only run slot is A's, so B's input waits for it.
    let b = start_user_thread(&t, "xt-slot-b", Some("go")).await;
    let host = t.host.clone();
    let (watcher, target) = (me.clone(), b.clone());
    let waiting = tokio::spawn(async move {
        host.mcp()
            .thread_wait(&watcher, wait_args(&target, 20_000))
            .await
    });
    eventually("b starts in the slot the watcher gave up", || {
        running(&t, &b)
    })
    .await;
    t.fake.finish_turn(&b, "done");
    let observed = tokio::time::timeout(WAIT, waiting).await.unwrap().unwrap();
    assert_eq!(value(&observed)["released"], "completed", "{observed:?}");
}

fn send_args(id: &ThreadId, text: &str, key: Option<&str>) -> goat2_host::api::ThreadSendArgs {
    goat2_host::api::ThreadSendArgs {
        thread_id: id.clone(),
        host: None,
        text: text.into(),
        mode: None,
        client_request_id: key.map(str::to_owned),
        wait_for_reply: None,
        wait_timeout_ms: None,
        reply_to: None,
        attachments: None,
        purpose: None,
        subject: None,
    }
}

fn accepted_from(t: &T, id: &ThreadId, text: &str) -> Option<goat2_contracts::InputAccepted> {
    events(t, id).into_iter().find_map(|e| match e {
        LogEvent::InputAccepted(a) if a.text == text => Some(a),
        _ => None,
    })
}

async fn start_with_mode(t: &T, key: &str, mode: goat2_contracts::RuntimeMode) -> ThreadId {
    let value = t
        .host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
            context_records: None,
            interaction_mode: None,
            attachments: None,
            machine: None,
            req_id: format!("r-{key}"),
            client_request_id: key.into(),
            kind: ThreadKind::User,
            title: Some(key.into()),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            model_selection: Some(selection()),
            runtime_mode: Some(mode),
            cwd: Some("/tmp".into()),
            text: Some("go".into()),
            mode: None,
            workspace_strategy: None,
            project_id: None,
        })
        .await
        .unwrap();
    value.thread_id.unwrap()
}

#[tokio::test]
async fn a_thread_sends_to_an_unrelated_local_thread_under_its_own_name() {
    let t = setup(manual()).await;
    let a = start_user_thread(&t, "xs-a", Some("go")).await;
    let b = start_user_thread(&t, "xs-b", Some("go")).await;
    eventually("a running", || running(&t, &a)).await;
    eventually("b running", || running(&t, &b)).await;
    let me = caller(&t, &a).await;

    let sent = t
        .host
        .mcp()
        .thread_send(&me, send_args(&b, "hello from a", Some("xs-1")))
        .await;
    assert_eq!(value(&sent)["threadId"], b.as_str(), "{sent:?}");
    let accepted = accepted_from(&t, &b, "hello from a").expect("b got the message");
    assert_eq!(accepted.sender_thread_id.as_ref(), Some(&a));
    // A keyed retry finds the first message instead of sending a second one.
    let again = t
        .host
        .mcp()
        .thread_send(&me, send_args(&b, "hello from a", Some("xs-1")))
        .await;
    assert_eq!(value(&again)["deduplicated"], true, "{again:?}");
    // Messaging another thread is not delegating to it: A gains no child round.
    assert_eq!(count(&t, &a, "child.started"), 0);

    // A worker child of A messages B the same way.
    let kid = start_child(&t, &me, "help").await;
    eventually("kid running", || running(&t, &kid)).await;
    let kid_caller = caller(&t, &kid).await;
    let from_kid = t
        .host
        .mcp()
        .thread_send(&kid_caller, send_args(&b, "hello from kid", None))
        .await;
    assert!(matches!(from_kid, SurfaceResult::Ok { .. }), "{from_kid:?}");
    assert_eq!(
        accepted_from(&t, &b, "hello from kid")
            .unwrap()
            .sender_thread_id
            .as_ref(),
        Some(&kid)
    );

    // Not to itself.
    let to_self = t
        .host
        .mcp()
        .thread_send(&me, send_args(&a, "echo", None))
        .await;
    assert_eq!(reason(&to_self), Some("not_allowed"), "{to_self:?}");
}

#[tokio::test]
async fn a_thread_cannot_message_an_archived_thread_or_one_with_broader_runtime_mode() {
    let t = setup(manual()).await;
    let narrow = start_with_mode(
        &t,
        "xs-narrow",
        goat2_contracts::RuntimeMode::ApprovalRequired,
    )
    .await;
    let broad = start_user_thread(&t, "xs-broad", Some("go")).await;
    let archived = start_user_thread(&t, "xs-archived", Some("go")).await;
    eventually("narrow running", || running(&t, &narrow)).await;
    eventually("broad running", || running(&t, &broad)).await;
    let low = caller(&t, &narrow).await;

    // Work an agent started (here the narrow thread's child) never escalates: refused outright.
    let kid = start_child(&t, &low, "help").await;
    eventually("kid running", || running(&t, &kid)).await;
    let kid_caller = caller(&t, &kid).await;
    let kid_up = t
        .host
        .mcp()
        .thread_send(&kid_caller, send_args(&broad, "escalate from kid", None))
        .await;
    assert_eq!(
        reason(&kid_up),
        Some("runtime_mode_escalation_denied"),
        "{kid_up:?}"
    );
    assert!(accepted_from(&t, &broad, "escalate from kid").is_none());

    // A person's own run asks that person before it reaches a broader thread (SOTA-7A
    // approveEscalation); nothing is delivered until they approve.
    let up = t
        .host
        .mcp()
        .thread_send(&low, send_args(&broad, "escalate", None))
        .await;
    assert!(
        matches!(&up, SurfaceResult::NeedsHuman { handoff, .. } if handoff.kind == "approval" && handoff.approval.is_some()),
        "{up:?}"
    );
    assert!(accepted_from(&t, &broad, "escalate").is_none());

    let high = caller(&t, &broad).await;
    t.host
        .command(ClientFrame::ArchiveThread {
            req_id: "r-xs-archive".into(),
            client_request_id: "xs-archive".into(),
            thread_id: archived.clone(),
            archived: true,
            machine: None,
        })
        .await
        .unwrap();
    let to_archived = t
        .host
        .mcp()
        .thread_send(&high, send_args(&archived, "anyone there", None))
        .await;
    assert_eq!(
        reason(&to_archived),
        Some("thread_not_sendable"),
        "{to_archived:?}"
    );
    // A thread with a narrower runtime mode takes the message.
    let down = t
        .host
        .mcp()
        .thread_send(&high, send_args(&narrow, "fine", None))
        .await;
    assert!(matches!(down, SurfaceResult::Ok { .. }), "{down:?}");
}

#[tokio::test]
async fn another_threads_message_never_undoes_a_persons_stop() {
    let t = setup(manual()).await;
    let a = start_user_thread(&t, "xs-stop-a", Some("go")).await;
    let b = start_user_thread(&t, "xs-stop-b", Some("go")).await;
    eventually("a running", || running(&t, &a)).await;
    eventually("b running", || running(&t, &b)).await;
    let me = caller(&t, &a).await;
    t.host
        .command(ClientFrame::StopThread {
            machine: None,
            req_id: "r-xs-stop".into(),
            client_request_id: "xs-stop".into(),
            thread_id: b.clone(),
            expected_run_id: None,
        })
        .await
        .unwrap();
    eventually("b stopped", || count(&t, &b, "run.finished") == 1).await;
    let refused = t
        .host
        .mcp()
        .thread_send(&me, send_args(&b, "wake up", None))
        .await;
    assert_eq!(reason(&refused), Some("thread_not_sendable"), "{refused:?}");
    assert!(accepted_from(&t, &b, "wake up").is_none());
    assert!(
        !running(&t, &b),
        "a foreign message restarted a stopped thread"
    );
}

#[tokio::test]
async fn a_lowered_card_does_not_open_a_turn_that_started_with_broader_mode() {
    let t = setup(manual()).await;
    let narrow = start_with_mode(
        &t,
        "xs-turn-narrow",
        goat2_contracts::RuntimeMode::ApprovalRequired,
    )
    .await;
    let broad = start_user_thread(&t, "xs-turn-broad", Some("go")).await;
    eventually("narrow running", || running(&t, &narrow)).await;
    eventually("broad running", || running(&t, &broad)).await;
    let low = caller(&t, &narrow).await;
    // The person lowers the broad thread's mode while its full-access turn still runs.
    t.host
        .command(ClientFrame::ChangeThread {
            machine: None,
            interaction_mode: None,
            req_id: "r-xs-lower".into(),
            client_request_id: "xs-lower".into(),
            thread_id: broad.clone(),
            model_selection: None,
            runtime_mode: Some(goat2_contracts::RuntimeMode::ApprovalRequired),
            follow_up_mode: None,
        })
        .await
        .unwrap();
    eventually("card lowered", || {
        t.host.store().card(&broad).is_some_and(|c| {
            c.engine.runtime_mode == goat2_contracts::RuntimeMode::ApprovalRequired
        })
    })
    .await;
    let into_turn = t
        .host
        .mcp()
        .thread_send(&low, send_args(&broad, "steer in", None))
        .await;
    assert_eq!(
        reason(&into_turn),
        Some("runtime_mode_escalation_denied"),
        "{into_turn:?}"
    );
    t.fake.finish_turn(&broad, "done");
    eventually("broad idle", || count(&t, &broad, "run.finished") == 1).await;
    let next_turn = t
        .host
        .mcp()
        .thread_send(&low, send_args(&broad, "next turn", None))
        .await;
    assert!(
        matches!(next_turn, SurfaceResult::Ok { .. }),
        "{next_turn:?}"
    );
}

/// GOAT 1 checks the target's runtime mode on every send, a parent's to its own child included
/// (OrchestratorMcpService.ts:3457 @9a305e95e5b, resolveRuntimeMode :410-421): a person who raises a
/// child above its parent's mode takes the child out of the parent's reach, and the refused send
/// registers no new child round.
#[tokio::test]
async fn a_parent_cannot_message_its_own_child_after_a_person_raised_the_child_above_it() {
    let t = setup(manual()).await;
    let parent = start_with_mode(
        &t,
        "xs-own-parent",
        goat2_contracts::RuntimeMode::ApprovalRequired,
    )
    .await;
    eventually("parent running", || running(&t, &parent)).await;
    let me = caller(&t, &parent).await;
    let kid = start_child(&t, &me, "help").await;
    eventually("kid running", || running(&t, &kid)).await;
    t.fake.finish_turn(&kid, "done");
    eventually("kid idle", || count(&t, &kid, "run.finished") == 1).await;
    let change = |key: &str, mode: goat2_contracts::RuntimeMode| ClientFrame::ChangeThread {
        machine: None,
        interaction_mode: None,
        req_id: format!("r-{key}"),
        client_request_id: key.into(),
        thread_id: kid.clone(),
        model_selection: None,
        runtime_mode: Some(mode),
        follow_up_mode: None,
    };
    t.host
        .command(change("xs-raise", goat2_contracts::RuntimeMode::FullAccess))
        .await
        .unwrap();
    eventually("kid raised", || {
        t.host
            .store()
            .card(&kid)
            .is_some_and(|c| c.engine.runtime_mode == goat2_contracts::RuntimeMode::FullAccess)
    })
    .await;
    let rounds = count(&t, &parent, "child.started");
    let refused = t
        .host
        .mcp()
        .thread_send(&me, send_args(&kid, "more work", None))
        .await;
    // The parent's run was started by a person, so the escalation waits for that person's
    // approval (SOTA-7A approveEscalation) instead of reaching the raised child.
    assert!(
        matches!(&refused, SurfaceResult::NeedsHuman { handoff, .. } if handoff.kind == "approval" && handoff.approval.is_some()),
        "{refused:?}"
    );
    assert!(accepted_from(&t, &kid, "more work").is_none());
    assert_eq!(
        count(&t, &parent, "child.started"),
        rounds,
        "a refused send registered a child round"
    );
    // Back at the parent's mode, the parent reaches its child again.
    t.host
        .command(change(
            "xs-lower-kid",
            goat2_contracts::RuntimeMode::ApprovalRequired,
        ))
        .await
        .unwrap();
    eventually("kid lowered", || {
        t.host.store().card(&kid).is_some_and(|c| {
            c.engine.runtime_mode == goat2_contracts::RuntimeMode::ApprovalRequired
        })
    })
    .await;
    let sent = t
        .host
        .mcp()
        .thread_send(&me, send_args(&kid, "more work", None))
        .await;
    assert!(matches!(sent, SurfaceResult::Ok { .. }), "{sent:?}");
    assert!(accepted_from(&t, &kid, "more work").is_some());
}

/// GOAT 1 refuses an agent's send to an archived thread whoever sends it, a parent included
/// (ThreadManagementService.ts:1326-1327 @9a305e95e5b). The refusal comes before the parent
/// registers a new child round, so the parent is not left waiting on a round that never started.
#[tokio::test]
async fn a_parent_cannot_message_its_archived_child_and_registers_no_round() {
    let t = setup(manual()).await;
    let parent = start_user_thread(&t, "xs-arch-parent", Some("go")).await;
    eventually("parent running", || running(&t, &parent)).await;
    let me = caller(&t, &parent).await;
    let kid = start_child(&t, &me, "help").await;
    eventually("kid running", || running(&t, &kid)).await;
    t.fake.finish_turn(&kid, "done");
    eventually("kid idle", || count(&t, &kid, "run.finished") == 1).await;
    t.host
        .command(ClientFrame::ArchiveThread {
            req_id: "r-xs-arch-kid".into(),
            client_request_id: "xs-arch-kid".into(),
            thread_id: kid.clone(),
            archived: true,
            machine: None,
        })
        .await
        .unwrap();
    eventually("kid archived", || {
        t.host
            .store()
            .card(&kid)
            .is_some_and(|c| c.archived_at.is_some())
    })
    .await;
    let rounds = count(&t, &parent, "child.started");
    let refused = t
        .host
        .mcp()
        .thread_send(&me, send_args(&kid, "after archive", None))
        .await;
    assert_eq!(reason(&refused), Some("thread_not_sendable"), "{refused:?}");
    assert!(accepted_from(&t, &kid, "after archive").is_none());
    assert_eq!(
        count(&t, &parent, "child.started"),
        rounds,
        "a refused send registered a child round"
    );
}
