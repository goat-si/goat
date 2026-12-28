use crate::HostMcp as _;
use std::collections::BTreeSet;
use std::sync::Arc;

use goat2_contracts::{
    DecisionOption, EngineConfig, ItemId, LogEvent, ModelSelection, NotifyKind, ParentRef,
    ProjectId, RequestKind, RunId, RuntimeMode, ThreadId, ThreadKind, UserNotified,
};
use serde_json::json;

use crate::api::{
    Caller, DecisionRequestArgs, ErrorCode, McpHost, ReportOutcome, ReportResultArgs,
    SurfaceResult, TaskCancelArgs, TaskReadArgs, ThreadLaunchArgs, ThreadListArgs, ThreadReadArgs,
    ThreadSearchArgs, ThreadSendArgs, ThreadUnwatchArgs, ThreadWaitArgs,
};
use crate::core::commands::{NewThread, create_thread};
use crate::core::{Host, HostOptions};
use crate::engine::fake::{FakeEngine, FakeScript};
use crate::stall::StallRecorder;
use crate::store::{LaneAStore, ThreadStore};

fn make_host() -> (tempfile::TempDir, Host, ThreadId, Caller) {
    make_host_with_faults(goat2_thread_store::Faults::default())
}

fn register_bot_fixture(host: &Host, thread: &ThreadId) {
    let bot: goat2_contracts::BotProfile = serde_json::from_value(json!({
        "botId":"bot-test", "name":"Test bot", "purpose":"test",
        "face":{"shape":"circle","color":"blue","goat":false},
        "role":"member", "sessionThreadId":thread,
        "defaultModelSelection":{"instanceId":"codex","model":"gpt-5"}
    }))
    .unwrap();
    host.bot_state().lock_bots().unwrap().push(bot);
}

#[tokio::test]
async fn host_completion_wake_is_not_fenced_by_the_wait_call_deadline() {
    use goat2_host_ports::brain_deadline::{BrainDeadline, CALL_BRAIN_DEADLINE};
    let (_dir, host, parent, _caller) = make_host();
    let target = ThreadId::new("completion-target");
    let deadline = BrainDeadline {
        until: std::time::Instant::now() - std::time::Duration::from_secs(1),
        until_wall_ms: 0,
    };
    CALL_BRAIN_DEADLINE
        .scope(
            deadline,
            host.wake_wait_completion(&parent, &target, json!({"outcome":"replied"})),
        )
        .await;
    let lines = host.store().read_after(&parent, 0).unwrap();
    assert_eq!(lines.iter().filter(|line| matches!(&line.event, LogEvent::InputAccepted(input) if matches!(input.from, goat2_contracts::InputSource::System) && input.text.contains(target.as_str()))).count(), 1);
    host.shutdown().await;
}

#[tokio::test]
async fn promoted_child_result_wakes_once_before_wait_is_polled() {
    let (dir, host, parent, caller) = make_host();
    let child = make_child(&host, &dir, &parent, "early-result", None);
    host.runtime_update(&child, |rt| rt.busy = true);
    let (mut live, _) = host.watch(&parent);
    let mut wait = Box::pin(host.wait_child(&caller, &child, Some(10_000)));
    assert!(futures_util::poll!(&mut wait).is_pending());
    let foreign = host.add_waiter_with_detached(
        &child,
        &ThreadId::new("foreign-thread"),
        RunId::new("foreign-run"),
        Arc::new(std::sync::atomic::AtomicBool::new(false)),
        true,
    );
    assert_eq!(
        host.promote_inflight_waits(
            &parent,
            &caller.run_id,
            goat2_contracts::InputId::new("followup")
        ),
        1
    );
    let outcome = super::super::ChildOutcome {
        child_thread_id: child.clone(),
        child_run_id: Some(RunId::new("child-run")),
        status: goat2_contracts::ChildResultStatus::Completed,
        summary: "done".into(),
        cursor: goat2_contracts::ThreadCursor {
            epoch: goat2_contracts::Epoch::new("e"),
            seq: 1,
        },
    };
    assert!(host.send(
        &parent,
        crate::core::actor::Msg::ChildResult {
            outcome,
            only_if_running: false
        }
    ));
    tokio::time::timeout(std::time::Duration::from_secs(2), async {
            loop {
                if let Ok(crate::api::ThreadLive::Line(line)) = live.recv().await
                    && let LogEvent::InputAccepted(input) = &line.event
                    && matches!(&input.from, goat2_contracts::InputSource::Child { thread_id } if thread_id == &child) { break; }
            }
        }).await.expect("child result woke caller");
    assert!(
        foreign.await.is_ok(),
        "independent waiter received the result"
    );
    crate::core::commands::ask(&host, &parent, |tx| {
        crate::core::actor::Msg::CancelWatchWakes(Vec::new(), tx)
    })
    .await
    .unwrap();
    let lines = host.store().read_after(&parent, 0).unwrap();
    assert_eq!(lines.iter().filter(|line| matches!(&line.event, LogEvent::ChildReported(report) if report.child_thread_id == child)).count(), 1);
    assert_eq!(lines.iter().filter(|line| matches!(&line.event, LogEvent::InputAccepted(input) if matches!(&input.from, goat2_contracts::InputSource::Child { thread_id } if thread_id == &child))).count(), 1);
    let SurfaceResult::Ok { value, .. } = wait.await else {
        panic!("wait failed")
    };
    assert_eq!(value["released"], "promoted_to_background");
    host.shutdown().await;
}

async fn promoted_foreign_wait_wakes(reply: bool, completes: bool) {
    use std::time::Duration;
    let (dir, host, parent, caller) = make_host();
    let target = make_top_level(&host, &dir, "watched", None);
    let run = RunId::new("watched-run");
    host.append(
        &target,
        vec![LogEvent::RunStarted(goat2_contracts::RunStarted {
            run_id: run.clone(),
            input_ids: Vec::new(),
            generation: 1,
            engine_ref: None,
        })],
    )
    .unwrap();
    host.runtime_update(&target, |rt| rt.busy = true);
    let args = ThreadWaitArgs {
        thread_id: target.clone(),
        timeout_ms: Some(if completes { 10_000 } else { 50 }),
        host: None,
        run_id: None,
        until_delegated_work_settled: None,
        after_seq: reply.then_some(0),
        input_id: None,
        return_reply: reply.then_some(true),
    };
    let (mut live, _) = host.watch(&parent);
    let mut wait = Box::pin(host.mcp().thread_wait(&caller, args));
    assert!(futures_util::poll!(&mut wait).is_pending());
    assert_eq!(
        host.promote_inflight_waits(
            &parent,
            &caller.run_id,
            goat2_contracts::InputId::new("followup")
        ),
        1
    );
    let SurfaceResult::Ok { value, .. } = wait.await else {
        panic!("wait failed")
    };
    assert_eq!(value["released"], "promoted_to_background");
    assert_eq!(value["wakesOnCompletion"], true);
    assert!(value["backgroundDeadlineMs"].as_u64().is_some());
    if completes {
        host.append(
            &target,
            vec![LogEvent::RunFinished(goat2_contracts::RunFinished {
                run_id: run,
                outcome: goat2_contracts::RunOutcome::Completed,
                reason: None,
                stopped_by: None,
                token_usage: None,
                model_unavailable: None,
            })],
        )
        .unwrap();
    }
    let wake = tokio::time::timeout(
        Duration::from_millis(if completes { 2_000 } else { 300 }),
        async {
            loop {
                if let Ok(crate::api::ThreadLive::Line(line)) = live.recv().await
                    && let LogEvent::InputAccepted(input) = &line.event
                    && matches!(input.from, goat2_contracts::InputSource::System)
                    && input.text.contains(target.as_str())
                {
                    break input.clone();
                }
            }
        },
    )
    .await;
    if completes {
        let input = wake.expect("background completion woke caller");
        assert!(input.text.contains("watched-run"));
        crate::core::commands::ask(&host, &parent, |tx| {
            crate::core::actor::Msg::CancelWatchWakes(Vec::new(), tx)
        })
        .await
        .unwrap();
        let count = host.store().read_after(&parent, 0).unwrap().iter().filter(|line| matches!(&line.event, LogEvent::InputAccepted(input) if matches!(input.from, goat2_contracts::InputSource::System) && input.text.contains(target.as_str()))).count();
        assert_eq!(count, 1);
    } else {
        assert!(wake.is_err(), "timeout must not wake caller");
    }
    host.shutdown().await;
}

#[tokio::test]
async fn promoted_foreign_run_end_wakes_on_completion() {
    promoted_foreign_wait_wakes(false, true).await;
}

#[tokio::test]
async fn promoted_foreign_reply_wakes_on_completion() {
    promoted_foreign_wait_wakes(true, true).await;
}

#[tokio::test]
async fn promoted_foreign_wait_timeout_does_not_wake() {
    promoted_foreign_wait_wakes(false, false).await;
}

#[tokio::test]
async fn host_shutdown_aborts_promoted_background_watch() {
    let (dir, host, parent, caller) = make_host();
    let target = make_top_level(&host, &dir, "shutdown-watch", None);
    let run = RunId::new("shutdown-watch-run");
    host.append(
        &target,
        vec![LogEvent::RunStarted(goat2_contracts::RunStarted {
            run_id: run.clone(),
            input_ids: Vec::new(),
            generation: 1,
            engine_ref: None,
        })],
    )
    .unwrap();
    host.runtime_update(&target, |rt| rt.busy = true);
    let (mut live, _) = host.watch(&parent);
    let mut wait = Box::pin(host.wait_run_end(&caller, &target, None, Some(10_000)));
    assert!(futures_util::poll!(&mut wait).is_pending());
    assert_eq!(
        host.promote_inflight_waits(
            &parent,
            &caller.run_id,
            goat2_contracts::InputId::new("followup")
        ),
        1
    );
    let SurfaceResult::Ok { value, .. } = wait.await else {
        panic!("wait failed")
    };
    assert_eq!(value["wakesOnCompletion"], true);
    let weak = Arc::downgrade(&host.inner);
    host.shutdown().await;
    host.append(
        &target,
        vec![LogEvent::RunFinished(goat2_contracts::RunFinished {
            run_id: run,
            outcome: goat2_contracts::RunOutcome::Completed,
            reason: None,
            stopped_by: None,
            token_usage: None,
            model_unavailable: None,
        })],
    )
    .unwrap();
    let wake = tokio::time::timeout(std::time::Duration::from_millis(300), async {
        loop {
            if let Ok(crate::api::ThreadLive::Line(line)) = live.recv().await
                && let LogEvent::InputAccepted(input) = &line.event
                && input.text.contains(target.as_str())
            {
                break;
            }
        }
    })
    .await;
    assert!(wake.is_err(), "shutdown must prevent a background wake");
    drop(host);
    assert!(
        weak.upgrade().is_none(),
        "background watch retained the host after shutdown"
    );
}

#[tokio::test]
async fn promoted_nonchild_outcome_wait_wakes_on_completion() {
    let (dir, host, parent, caller) = make_host();
    let target = make_top_level(&host, &dir, "launched", None);
    host.runtime_update(&target, |rt| rt.busy = true);
    let (mut live, _) = host.watch(&parent);
    let mut wait = Box::pin(host.wait_child(&caller, &target, Some(10_000)));
    assert!(futures_util::poll!(&mut wait).is_pending());
    assert_eq!(
        host.promote_inflight_waits(
            &parent,
            &caller.run_id,
            goat2_contracts::InputId::new("followup")
        ),
        1
    );
    let SurfaceResult::Ok { value, .. } = wait.await else {
        panic!("wait failed")
    };
    assert_eq!(value["wakesOnCompletion"], true);
    assert_eq!(value["threadId"], target.as_str());
    let outcome = super::super::ChildOutcome {
        child_thread_id: target.clone(),
        child_run_id: Some(RunId::new("launched-run")),
        status: goat2_contracts::ChildResultStatus::Completed,
        summary: "done".into(),
        cursor: goat2_contracts::ThreadCursor {
            epoch: goat2_contracts::Epoch::new("e"),
            seq: 1,
        },
    };
    assert!(host.deliver_to_waiters(&outcome));
    let input = tokio::time::timeout(std::time::Duration::from_secs(2), async {
        loop {
            if let Ok(crate::api::ThreadLive::Line(line)) = live.recv().await
                && let LogEvent::InputAccepted(input) = &line.event
                && matches!(input.from, goat2_contracts::InputSource::System)
                && input.text.contains(target.as_str())
            {
                break input.clone();
            }
        }
    })
    .await
    .expect("launched result woke caller");
    assert!(input.text.contains("launched-run"));
    crate::core::commands::ask(&host, &parent, |tx| {
        crate::core::actor::Msg::CancelWatchWakes(Vec::new(), tx)
    })
    .await
    .unwrap();
    let count = host.store().read_after(&parent, 0).unwrap().iter().filter(|line| matches!(&line.event, LogEvent::InputAccepted(input) if matches!(input.from, goat2_contracts::InputSource::System) && input.text.contains(target.as_str()))).count();
    assert_eq!(count, 1);
    host.shutdown().await;
}

#[tokio::test]
async fn promotion_closes_outcome_receiver_before_late_delivery() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let (dir, host, parent, caller) = make_host();
    let child = make_child(&host, &dir, &parent, "race", None);
    host.runtime_update(&child, |rt| rt.busy = true);
    let mut wait = Box::pin(host.wait_child(&caller, &child, Some(10_000)));
    assert!(futures_util::poll!(&mut wait).is_pending());
    let sender = host
        .waiters()
        .lock()
        .unwrap()
        .remove(&child)
        .unwrap()
        .pop()
        .unwrap()
        .tx;
    let outcome = super::super::ChildOutcome {
        child_thread_id: child.clone(),
        child_run_id: None,
        status: goat2_contracts::ChildResultStatus::Completed,
        summary: "done".into(),
        cursor: goat2_contracts::ThreadCursor {
            epoch: goat2_contracts::Epoch::new("e"),
            seq: 1,
        },
    };
    let rejected = Arc::new(AtomicBool::new(false));
    let observed = rejected.clone();
    *crate::core::peer_exec::PROMOTION_RACE_HOOK.lock().unwrap() = Some((
        child.clone(),
        Box::new(move || {
            observed.store(sender.send(outcome).is_err(), Ordering::SeqCst);
        }),
    ));
    assert_eq!(
        host.promote_inflight_waits(
            &parent,
            &caller.run_id,
            goat2_contracts::InputId::new("followup")
        ),
        1
    );
    let SurfaceResult::Ok { value, .. } = wait.await else {
        panic!("wait failed")
    };
    assert_eq!(value["released"], "promoted_to_background");
    assert!(
        rejected.load(Ordering::SeqCst),
        "late outcome must be returned to its sender for fallback delivery"
    );
    // The start/continue wait owns a separately registered outcome receiver.
    let (dir, host, parent, caller) = make_host();
    let child = make_child(&host, &dir, &parent, "start-race", None);
    host.runtime_update(&child, |rt| rt.busy = true);
    let (guard, promotion) = host.register_inflight_wait(
        &parent,
        &caller.run_id,
        super::super::wait_promotion::InflightWaitKind::StartWait,
        Some(&child),
    );
    let rx = host.add_waiter_with_detached(
        &child,
        &caller.thread_id,
        caller.run_id.clone(),
        guard.detached_flag(),
        false,
    );
    let mut wait = Box::pin(host.mcp().wait_started_child(
        &caller,
        &child,
        std::time::Duration::from_secs(10),
        rx,
        promotion,
    ));
    assert!(futures_util::poll!(&mut wait).is_pending());
    let sender = host
        .waiters()
        .lock()
        .unwrap()
        .remove(&child)
        .unwrap()
        .pop()
        .unwrap()
        .tx;
    let outcome = super::super::ChildOutcome {
        child_thread_id: child.clone(),
        child_run_id: None,
        status: goat2_contracts::ChildResultStatus::Completed,
        summary: "done".into(),
        cursor: goat2_contracts::ThreadCursor {
            epoch: goat2_contracts::Epoch::new("e"),
            seq: 1,
        },
    };
    let rejected = Arc::new(AtomicBool::new(false));
    let observed = rejected.clone();
    *crate::core::peer_exec::PROMOTION_RACE_HOOK.lock().unwrap() = Some((
        child.clone(),
        Box::new(move || {
            observed.store(sender.send(outcome).is_err(), Ordering::SeqCst);
        }),
    ));
    assert_eq!(
        host.promote_inflight_waits(
            &parent,
            &caller.run_id,
            goat2_contracts::InputId::new("followup")
        ),
        1
    );
    let SurfaceResult::Ok { value, .. } = wait.await else {
        panic!("wait failed")
    };
    assert_eq!(value["released"], "promoted_to_background");
    assert!(rejected.load(Ordering::SeqCst));
    drop(guard);
}

#[tokio::test]
async fn wait_run_end_and_reply_wait_promote_on_human_message_but_ignore_system_or_child_input() {
    use crate::core::actor::{Msg, NewInput};
    use crate::core::commands::ask;
    use goat2_contracts::{InputMode, InputSource};
    use std::time::Duration;

    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(LaneAStore::open(dir.path()).unwrap().0);
    let fake = Arc::new(FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    }));
    let host = Host::open(
        HostOptions::new(
            dir.path().to_path_buf(),
            1,
            "test".into(),
            dir.path().display().to_string(),
        ),
        store,
        fake.clone(),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    let bot = host.bots_snapshot()[0].session_thread_id.clone();
    let input = |key: &str, from, mode| NewInput {
        caller_run: None,
        from,
        created_by: None,
        sender_thread_id: None,
        creation_source: None,
        text: key.into(),
        attachments: Vec::new(),
        context_records: Vec::new(),
        mode: Some(mode),
        client_request_id: key.into(),
        kind: None,
        source: None,
        request_hash: None,
        target_boundary: None,
        model_override: None,
        quoted_message: None,
        trigger: None,
    };
    ask(&host, &bot, |tx| {
        Msg::Input(input("start", InputSource::User, InputMode::Followup), tx)
    })
    .await
    .unwrap();
    let caller = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Some(rt) = host.runtime_of(&bot)
                && let Some(run_id) = rt.active_run
            {
                break Caller {
                    thread_id: bot.clone(),
                    run_id,
                    process_generation: rt.process_generation,
                    kind: ThreadKind::Bot,
                };
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("bot started");
    let target = make_top_level(&host, &dir, "watched", None);
    host.runtime_update(&target, |rt| rt.busy = true);
    let args = ThreadWaitArgs {
        thread_id: target.clone(),
        timeout_ms: Some(10_000),
        host: None,
        run_id: None,
        until_delegated_work_settled: None,
        after_seq: Some(0),
        input_id: None,
        return_reply: Some(true),
    };
    let mut reply = Box::pin(host.mcp().thread_wait_reply(&caller, args));
    let mut run = Box::pin(host.wait_run_end(&caller, &target, None, Some(10_000)));
    assert!(futures_util::poll!(&mut reply).is_pending());
    assert!(futures_util::poll!(&mut run).is_pending());
    ask(&host, &bot, |tx| {
        Msg::Input(
            input("system", InputSource::System, InputMode::Followup),
            tx,
        )
    })
    .await
    .unwrap();
    assert!(futures_util::poll!(&mut reply).is_pending());
    assert!(futures_util::poll!(&mut run).is_pending());
    ask(&host, &bot, |tx| {
        Msg::Input(
            input(
                "child",
                InputSource::Child {
                    thread_id: target.clone(),
                },
                InputMode::Followup,
            ),
            tx,
        )
    })
    .await
    .unwrap();
    assert!(futures_util::poll!(&mut reply).is_pending());
    assert!(futures_util::poll!(&mut run).is_pending());
    let mut agent = input("agent", InputSource::User, InputMode::Followup);
    agent.created_by = Some(goat2_contracts::Actor::Agent);
    ask(&host, &bot, |tx| Msg::Input(agent, tx)).await.unwrap();
    assert!(futures_util::poll!(&mut reply).is_pending());
    assert!(futures_util::poll!(&mut run).is_pending());
    let ack = ask(&host, &bot, |tx| {
        Msg::Input(
            input("followup", InputSource::User, InputMode::Followup),
            tx,
        )
    })
    .await
    .unwrap();
    let SurfaceResult::Ok { value, .. } = tokio::time::timeout(Duration::from_secs(1), &mut run)
        .await
        .unwrap()
    else {
        panic!("run wait failed")
    };
    assert_eq!(value["triggerInputId"], ack.input_id.as_str());
    let SurfaceResult::Ok { value, .. } = tokio::time::timeout(Duration::from_secs(1), &mut reply)
        .await
        .expect("reply promoted")
    else {
        panic!("reply wait failed")
    };
    assert_eq!(value["released"], "promoted_to_background");
    assert_eq!(value["triggerInputId"], ack.input_id.as_str());
    let args = ThreadWaitArgs {
        thread_id: target.clone(),
        timeout_ms: Some(10_000),
        host: None,
        run_id: None,
        until_delegated_work_settled: None,
        after_seq: Some(0),
        input_id: None,
        return_reply: Some(true),
    };
    let mut reply = Box::pin(host.mcp().thread_wait_reply(&caller, args));
    let mut run = Box::pin(host.wait_run_end(&caller, &target, None, Some(10_000)));
    assert!(futures_util::poll!(&mut reply).is_pending());
    assert!(futures_util::poll!(&mut run).is_pending());
    let ack = ask(&host, &bot, |tx| {
        Msg::Input(input("steer", InputSource::User, InputMode::Steer), tx)
    })
    .await
    .unwrap();
    for result in [
        tokio::time::timeout(Duration::from_secs(1), &mut run)
            .await
            .unwrap(),
        tokio::time::timeout(Duration::from_secs(1), &mut reply)
            .await
            .unwrap(),
    ] {
        let SurfaceResult::Ok { value, .. } = result else {
            panic!("wait failed")
        };
        assert_eq!(value["released"], "promoted_to_background");
        assert_eq!(value["triggerInputId"], ack.input_id.as_str());
    }
    let args: crate::api::ThreadStartMcpInput =
        serde_json::from_value(json!({"task":"child task", "mode":"wait"})).unwrap();
    let mut start = Box::pin(host.mcp().thread_start(&caller, args));
    let child = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            assert!(
                futures_util::poll!(&mut start).is_pending(),
                "start returned before promotion"
            );
            if let Some(child) = host.wait_mode_children(&caller.run_id).first() {
                break child.clone();
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("child wait registered");
    ask(&host, &bot, |tx| {
        Msg::Input(
            input("start-followup", InputSource::User, InputMode::Followup),
            tx,
        )
    })
    .await
    .unwrap();
    let SurfaceResult::Ok { value, .. } = tokio::time::timeout(Duration::from_secs(1), &mut start)
        .await
        .expect("start wait promoted")
    else {
        panic!("start wait failed")
    };
    assert_eq!(value["released"], "promoted_to_background");
    assert_eq!(value["childThreadId"], child.as_str());
    tokio::time::timeout(Duration::from_secs(10), async {
        while fake.active_turn(&child).is_none() || fake.active_turn(&bot).is_none() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("child turn started");
    assert!(fake.finish_turn(&child, "review done"));
    tokio::time::timeout(Duration::from_secs(10), async {
        while host.runtime_of(&child).is_some_and(|rt| rt.busy) {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("child completed");
    let args: crate::api::ThreadStartMcpInput = serde_json::from_value(
        json!({"task":"review again", "role":"review", "mode":"wait", "continueFrom":child}),
    )
    .unwrap();
    let mut continued = Box::pin(host.mcp().thread_start(&caller, args));
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            assert!(
                futures_util::poll!(&mut continued).is_pending(),
                "continuation returned early"
            );
            if host.waiting_on(&child) {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("continuation wait registered");
    ask(&host, &bot, |tx| {
        Msg::Input(
            input("continue-followup", InputSource::User, InputMode::Followup),
            tx,
        )
    })
    .await
    .unwrap();
    let SurfaceResult::Ok { value, .. } =
        tokio::time::timeout(Duration::from_secs(1), &mut continued)
            .await
            .expect("continuation promoted")
    else {
        panic!("continuation failed")
    };
    assert_eq!(value["released"], "promoted_to_background");
    assert_eq!(value["childThreadId"], child.as_str());
    tokio::time::timeout(Duration::from_secs(10), async {
        while fake.active_turn(&child).is_none() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("continued child started");
    host.record_wait_mode(&caller.run_id, &child);
    let mut child_wait = Box::pin(host.wait_child(&caller, &child, Some(10_000)));
    assert!(futures_util::poll!(&mut child_wait).is_pending());
    let control = make_child(&host, &dir, &bot, "control", None);
    ask(&host, &control, |tx| {
        Msg::Input(
            input("control", InputSource::System, InputMode::Followup),
            tx,
        )
    })
    .await
    .unwrap();
    tokio::time::timeout(Duration::from_secs(10), async {
        while fake.active_turn(&control).is_none() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("control child started");
    host.record_wait_mode(&caller.run_id, &control);
    let reply_child = make_child(&host, &dir, &bot, "reply-child", None);
    ask(&host, &reply_child, |tx| {
        Msg::Input(
            input(
                "reply-child-start",
                InputSource::System,
                InputMode::Followup,
            ),
            tx,
        )
    })
    .await
    .unwrap();
    tokio::time::timeout(Duration::from_secs(10), async {
        while fake.active_turn(&reply_child).is_none() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("reply child started");
    host.record_wait_mode(&caller.run_id, &reply_child);
    let reply_args = ThreadWaitArgs {
        thread_id: reply_child.clone(),
        timeout_ms: Some(10_000),
        host: None,
        run_id: None,
        until_delegated_work_settled: None,
        after_seq: Some(0),
        input_id: None,
        return_reply: Some(true),
    };
    let mut reply_child_wait = Box::pin(host.mcp().thread_wait_reply(&caller, reply_args));
    assert!(futures_util::poll!(&mut reply_child_wait).is_pending());
    ask(&host, &bot, |tx| {
        Msg::Input(
            input(
                "child-followup-again",
                InputSource::User,
                InputMode::Followup,
            ),
            tx,
        )
    })
    .await
    .unwrap();
    // Do not poll child_wait: the actor must detach before processing the next input.
    let mut interrupt_wait = Box::pin(host.wait_run_end(&caller, &target, None, Some(10_000)));
    assert!(futures_util::poll!(&mut interrupt_wait).is_pending());
    ask(&host, &bot, |tx| {
        Msg::Input(
            input("interrupt", InputSource::User, InputMode::Interrupt),
            tx,
        )
    })
    .await
    .unwrap();
    assert!(futures_util::poll!(&mut interrupt_wait).is_pending());
    drop(interrupt_wait);
    tokio::time::timeout(Duration::from_secs(10), async {
            while !fake.calls().iter().any(|call| matches!(call, crate::engine::fake::FakeCall::Interrupt { thread_id, .. } if thread_id == &control)) {
                tokio::task::yield_now().await;
            }
        }).await.expect("control child interrupted");
    ask(&host, &child, |tx| Msg::CancelWatchWakes(Vec::new(), tx))
        .await
        .unwrap();
    assert!(!fake.calls().iter().any(|call| matches!(call, crate::engine::fake::FakeCall::Interrupt { thread_id, .. } if thread_id == &child)));
    assert!(host.runtime_of(&child).is_some_and(|rt| rt.busy));
    ask(&host, &reply_child, |tx| {
        Msg::CancelWatchWakes(Vec::new(), tx)
    })
    .await
    .unwrap();
    assert!(!fake.calls().iter().any(|call| matches!(call, crate::engine::fake::FakeCall::Interrupt { thread_id, .. } if thread_id == &reply_child)), "reply-wait child must not be interrupted");
    assert!(host.runtime_of(&reply_child).is_some_and(|rt| rt.busy));
    let SurfaceResult::Ok { value, .. } =
        tokio::time::timeout(Duration::from_secs(1), &mut reply_child_wait)
            .await
            .expect("reply wait promoted")
    else {
        panic!("reply wait failed")
    };
    assert_eq!(value["released"], "promoted_to_background");
    let SurfaceResult::Ok { value, .. } =
        tokio::time::timeout(Duration::from_secs(1), &mut child_wait)
            .await
            .expect("child wait promoted")
    else {
        panic!("child wait failed")
    };
    assert_eq!(value["released"], "promoted_to_background");

    let worker = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Some(rt) = host.runtime_of(&child)
                && let Some(run_id) = rt.active_run
            {
                break Caller {
                    thread_id: child.clone(),
                    run_id,
                    process_generation: rt.process_generation,
                    kind: ThreadKind::Worker,
                };
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("worker started");
    let mut worker_wait = Box::pin(host.wait_run_end(&worker, &target, None, Some(10_000)));
    assert!(futures_util::poll!(&mut worker_wait).is_pending());
    ask(&host, &child, |tx| {
        Msg::Input(
            input("worker-followup", InputSource::User, InputMode::Followup),
            tx,
        )
    })
    .await
    .unwrap();
    assert!(futures_util::poll!(&mut worker_wait).is_pending());
    drop(worker_wait);
    host.shutdown().await;
}

#[tokio::test]
async fn promoted_wait_child_survives_parent_run_finish() {
    use crate::core::actor::{Msg, NewInput};
    use crate::core::commands::ask;
    use goat2_contracts::{InputMode, InputSource};
    use std::time::Duration;
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(LaneAStore::open(dir.path()).unwrap().0);
    let fake = Arc::new(FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    }));
    let host = Host::open(
        HostOptions::new(
            dir.path().to_path_buf(),
            1,
            "test".into(),
            dir.path().display().to_string(),
        ),
        store,
        fake.clone(),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    let bot = host.bots_snapshot()[0].session_thread_id.clone();
    let input = |key: &str, from| NewInput {
        caller_run: None,
        from,
        created_by: None,
        sender_thread_id: None,
        creation_source: None,
        text: key.into(),
        attachments: Vec::new(),
        context_records: Vec::new(),
        mode: Some(InputMode::Followup),
        client_request_id: key.into(),
        kind: None,
        source: None,
        request_hash: None,
        target_boundary: None,
        model_override: None,
        quoted_message: None,
        trigger: None,
    };
    ask(&host, &bot, |tx| {
        Msg::Input(input("start", InputSource::User), tx)
    })
    .await
    .unwrap();
    let caller = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Some(rt) = host.runtime_of(&bot)
                && let Some(run_id) = rt.active_run
                && fake.active_turn(&bot).is_some()
            {
                break Caller {
                    thread_id: bot.clone(),
                    run_id,
                    process_generation: rt.process_generation,
                    kind: ThreadKind::Bot,
                };
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("parent started");
    let child = make_child(&host, &dir, &bot, "child", None);
    ask(&host, &child, |tx| {
        Msg::Input(input("child-start", InputSource::System), tx)
    })
    .await
    .unwrap();
    tokio::time::timeout(Duration::from_secs(10), async {
        while fake.active_turn(&child).is_none() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("child started");
    host.record_wait_mode(&caller.run_id, &child);
    let mut wait = Box::pin(host.wait_child(&caller, &child, Some(10_000)));
    assert!(futures_util::poll!(&mut wait).is_pending());
    ask(&host, &bot, |tx| {
        Msg::Input(input("followup", InputSource::User), tx)
    })
    .await
    .unwrap();
    let SurfaceResult::Ok { value, .. } = tokio::time::timeout(Duration::from_secs(1), &mut wait)
        .await
        .expect("wait promoted")
    else {
        panic!("wait failed")
    };
    assert_eq!(value["released"], "promoted_to_background");
    assert!(fake.finish_turn(&bot, "done"));
    tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                if host.store().read_after(&bot, 0).unwrap().iter().any(|line| matches!(&line.event, LogEvent::RunFinished(finished) if finished.run_id == caller.run_id)) { break; }
                tokio::task::yield_now().await;
            }
        }).await.expect("parent finished");
    ask(&host, &bot, |tx| Msg::CancelWatchWakes(Vec::new(), tx))
        .await
        .unwrap();
    ask(&host, &child, |tx| Msg::CancelWatchWakes(Vec::new(), tx))
        .await
        .unwrap();
    assert!(!fake.calls().iter().any(|call| matches!(call, crate::engine::fake::FakeCall::Interrupt { thread_id, .. } if thread_id == &child)));
    assert!(host.runtime_of(&child).is_some_and(|rt| rt.busy));
    host.shutdown().await;
}

#[tokio::test]
async fn wait_run_end_promotes_a_non_child_wait() {
    let (dir, host, parent, caller) = make_host();
    let target = make_top_level(&host, &dir, "watched", None);
    host.runtime_update(&target, |rt| rt.busy = true);
    let mut wait = Box::pin(host.wait_run_end(&caller, &target, None, Some(10_000)));
    assert!(futures_util::poll!(&mut wait).is_pending());
    assert_eq!(
        host.promote_inflight_waits(
            &parent,
            &caller.run_id,
            goat2_contracts::InputId::new("followup")
        ),
        1
    );
    let SurfaceResult::Ok { value, .. } = wait.await else {
        panic!("wait failed")
    };
    assert_eq!(value["released"], "promoted_to_background");
    assert_eq!(value["threadId"], target.as_str());
}

#[tokio::test]
async fn delegated_work_settlement_returns_when_child_wait_is_promoted() {
    let (dir, host, parent, caller) = make_host();
    let child = make_child(&host, &dir, &parent, "child", None);
    host.runtime_update(&child, |rt| rt.busy = true);
    let args = ThreadWaitArgs {
        thread_id: child,
        timeout_ms: Some(10_000),
        host: None,
        run_id: None,
        until_delegated_work_settled: Some(true),
        after_seq: None,
        input_id: None,
        return_reply: None,
    };
    let mut wait = Box::pin(host.mcp().thread_wait(&caller, args));
    assert!(futures_util::poll!(&mut wait).is_pending());
    assert_eq!(
        host.promote_inflight_waits(
            &parent,
            &caller.run_id,
            goat2_contracts::InputId::new("followup")
        ),
        1
    );
    let SurfaceResult::Ok { value, .. } = wait.await else {
        panic!("wait failed")
    };
    assert_eq!(value["released"], "promoted_to_background");
    assert_eq!(value["delegatedWorkSettled"], false);
}

#[tokio::test]
async fn wait_child_promotes_to_background_on_human_followup_and_delivers_child_reported_later() {
    let (dir, host, parent, caller) = make_host();
    let child = make_child(&host, &dir, &parent, "child", None);
    host.runtime_update(&child, |rt| rt.busy = true);
    let waiting = host.clone();
    let c = caller.clone();
    let id = child.clone();
    let task = tokio::spawn(async move { waiting.wait_child(&c, &id, Some(10_000)).await });
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while !host.waiting_on(&child) {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let input = goat2_contracts::InputId::new("followup");
    assert_eq!(
        host.promote_inflight_waits(&parent, &RunId::new("other"), input.clone()),
        0
    );
    assert_eq!(
        host.promote_inflight_waits(&parent, &caller.run_id, input),
        1
    );
    let SurfaceResult::Ok { value, .. } = task.await.unwrap() else {
        panic!("wait failed")
    };
    assert_eq!(value["released"], "promoted_to_background");
    assert_eq!(value["triggerInputId"], "followup");
    assert_eq!(
        host.store().card(&child).unwrap().parent.unwrap().thread_id,
        parent
    );
    assert!(!host.waiting_on(&child));
    let outcome = super::super::ChildOutcome {
        child_thread_id: child.clone(),
        child_run_id: None,
        status: goat2_contracts::ChildResultStatus::Completed,
        summary: "done".into(),
        cursor: goat2_contracts::ThreadCursor {
            epoch: goat2_contracts::Epoch::new("e"),
            seq: 1,
        },
    };
    assert!(host.send(
        &parent,
        crate::core::actor::Msg::ChildResult {
            outcome,
            only_if_running: false
        }
    ));
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
            loop {
                let lines = host.store().read_after(&parent, 0).unwrap();
                if lines.iter().any(|line| matches!(&line.event, LogEvent::ChildReported(report) if report.child_thread_id == child))
                    && lines.iter().any(|line| matches!(&line.event, LogEvent::InputAccepted(input) if matches!(&input.from, goat2_contracts::InputSource::Child { thread_id } if thread_id == &child))) {
                    break;
                }
                tokio::task::yield_now().await;
            }
        }).await.expect("child report wakes parent");
    host.shutdown().await;
}

#[tokio::test]
async fn wait_child_promotion_does_not_cascade_stop_child_when_parent_run_ends_or_interrupts() {
    let (dir, host, parent, caller) = make_host();
    let child = make_child(&host, &dir, &parent, "child", None);
    host.runtime_update(&child, |rt| rt.busy = true);
    host.record_wait_mode(&caller.run_id, &child);
    let waiting = host.clone();
    let c = caller.clone();
    let id = child.clone();
    let task = tokio::spawn(async move { waiting.wait_child(&c, &id, Some(10_000)).await });
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while !host.waiting_on(&child) {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    host.promote_inflight_waits(
        &parent,
        &caller.run_id,
        goat2_contracts::InputId::new("followup"),
    );
    task.await.unwrap();
    assert!(!host.wait_mode_children(&caller.run_id).contains(&child));
    assert!(host.runtime_of(&child).unwrap().busy);
}

#[tokio::test]
async fn wait_child_timeout_prunes_waiter() {
    let (dir, host, parent, caller) = make_host();
    let child = make_child(&host, &dir, &parent, "child", None);
    host.runtime_update(&child, |rt| rt.busy = true);
    let SurfaceResult::Ok { value, .. } = host.wait_child(&caller, &child, Some(1)).await else {
        panic!("wait failed")
    };
    assert_eq!(value["released"], "timeout");
    assert!(!host.waiters().lock().unwrap().contains_key(&child));
}

#[tokio::test]
async fn wait_child_promotion_race_preserves_already_delivered_outcome() {
    let (dir, host, parent, caller) = make_host();
    let child = make_child(&host, &dir, &parent, "child", None);
    host.runtime_update(&child, |rt| rt.busy = true);
    let mut wait = Box::pin(host.wait_child(&caller, &child, Some(10_000)));
    assert!(futures_util::poll!(&mut wait).is_pending());
    let outcome = super::super::ChildOutcome {
        child_thread_id: child.clone(),
        child_run_id: None,
        status: goat2_contracts::ChildResultStatus::Completed,
        summary: "done".into(),
        cursor: goat2_contracts::ThreadCursor {
            epoch: goat2_contracts::Epoch::new("e"),
            seq: 1,
        },
    };
    assert!(host.deliver_to_waiters(&outcome));
    host.promote_inflight_waits(
        &parent,
        &caller.run_id,
        goat2_contracts::InputId::new("followup"),
    );
    let SurfaceResult::Ok { value, .. } = wait.await else {
        panic!("wait failed")
    };
    assert_eq!(value["released"], "completed");
}

#[tokio::test]
async fn mcp_plan_probe_does_not_block_stop_or_other_command() {
    use crate::api::WsHost;
    use std::time::Duration;

    for path in ["thread.start", "task.create", "thread.launch"] {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(LaneAStore::open(dir.path()).unwrap().0);
        let fake = FakeEngine::new(FakeScript {
            auto_finish: false,
            ..FakeScript::default()
        });
        fake.set_supports_plan_mode(true);
        fake.set_probe(Ok(serde_json::from_value(json!({"installed":true,"version":"1","status":"ready","auth":{"status":"authenticated"},"models":[],"checkedAt":"2026-12-02T00:00:00Z"})).unwrap()));
        let mut opts = HostOptions::new(
            dir.path().to_path_buf(),
            1,
            "token".into(),
            dir.path().display().to_string(),
        );
        opts.plan_mode_enabled = true;
        let host = Host::open(
            opts,
            store,
            Arc::new(fake.clone()),
            StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();
        let card = create_thread(
            &host,
            None,
            NewThread {
                project_id: None,
                kind: ThreadKind::User,
                side_chat_of: None,
                title: "caller".into(),
                bot_id: None,
                parent: None,
                launched_by: None,
                engine: EngineConfig {
                    additional_workspace_roots: None,
                    interaction_mode: None,
                    provider_instance_id: "codex".into(),
                    model_selection: ModelSelection {
                        instance_id: "codex".into(),
                        model: "m".into(),
                        options: None,
                    },
                    runtime_mode: RuntimeMode::Auto,
                    cwd: dir.path().display().to_string(),
                },
                bot_work_kind: None,
            },
        )
        .unwrap();
        let send = json!({"type":"send_input","reqId":"r","clientRequestId":"start","threadId":card.id,"text":"start","mode":"followup"});
        host.command(serde_json::from_value(send).unwrap())
            .await
            .unwrap();
        let run_id = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                if let Some(run) = host.runtime_of(&card.id).and_then(|rt| rt.active_run) {
                    break run;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("caller run started");
        let generation = host.runtime_of(&card.id).unwrap().process_generation;
        let caller = Caller {
            thread_id: card.id.clone(),
            run_id,
            kind: ThreadKind::User,
            process_generation: generation,
        };
        let hold = fake.hold_probes();
        let h = host.clone();
        let p = path.to_owned();
        let launch = tokio::spawn(async move {
            match p.as_str() {
                "thread.start" => {
                    h.mcp()
                        .thread_start(
                            &caller,
                            serde_json::from_value(
                                json!({"task":"child","interactionMode":"plan"}),
                            )
                            .unwrap(),
                        )
                        .await
                }
                "task.create" => {
                    h.mcp()
                        .task_create(
                            &caller,
                            serde_json::from_value(
                                json!({"task":"child","interactionMode":"plan"}),
                            )
                            .unwrap(),
                        )
                        .await
                }
                _ => {
                    h.mcp()
                        .thread_launch(
                            &caller,
                            serde_json::from_value(
                                json!({"title":"child","interactionMode":"plan"}),
                            )
                            .unwrap(),
                        )
                        .await
                }
            }
        });
        tokio::time::timeout(Duration::from_secs(10), async {
            while fake.probes() == 0 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("probe started");
        let stop =
            json!({"type":"stop_thread","reqId":"r","clientRequestId":"stop","threadId":card.id});
        tokio::time::timeout(
            Duration::from_secs(3),
            host.command(serde_json::from_value(stop).unwrap()),
        )
        .await
        .expect("Stop must pass the held probe")
        .unwrap();
        let other = json!({"type":"start_thread","reqId":"r","clientRequestId":"other","kind":"user","modelSelection":{"instanceId":"codex","model":"m"}});
        tokio::time::timeout(
            Duration::from_secs(3),
            host.command(serde_json::from_value(other).unwrap()),
        )
        .await
        .expect("unrelated command must pass the held probe")
        .unwrap();
        tokio::time::timeout(Duration::from_secs(10), async {
            while host
                .runtime_of(&card.id)
                .and_then(|rt| rt.active_run)
                .is_some()
            {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("stopped run ended");
        hold.release();
        let result = tokio::time::timeout(Duration::from_secs(10), launch)
            .await
            .unwrap()
            .unwrap();
        assert!(
            matches!(result, SurfaceResult::Error { .. }),
            "stopped caller must not create a child: {path}: {result:?}"
        );
        host.shutdown().await;
    }
}

fn make_host_with_faults(
    faults: goat2_thread_store::Faults,
) -> (tempfile::TempDir, Host, ThreadId, Caller) {
    let dir = tempfile::tempdir().unwrap();
    make_host_in_with_faults(dir, faults)
}

fn make_host_in(dir: tempfile::TempDir) -> (tempfile::TempDir, Host, ThreadId, Caller) {
    make_host_in_with_faults(dir, goat2_thread_store::Faults::default())
}

fn make_host_in_with_faults(
    dir: tempfile::TempDir,
    faults: goat2_thread_store::Faults,
) -> (tempfile::TempDir, Host, ThreadId, Caller) {
    make_host_with_plan(dir, faults, false)
}

fn make_host_with_plan(
    dir: tempfile::TempDir,
    faults: goat2_thread_store::Faults,
    plan: bool,
) -> (tempfile::TempDir, Host, ThreadId, Caller) {
    let store: Arc<dyn ThreadStore> = Arc::new(
        LaneAStore::open_with_options(
            dir.path(),
            goat2_thread_store::StoreOptions {
                faults,
                ..Default::default()
            },
        )
        .unwrap()
        .0,
    );
    let mut opts = HostOptions::new(
        dir.path().to_path_buf(),
        1,
        "ui-token".into(),
        dir.path().display().to_string(),
    );
    opts.plan_mode_enabled = plan;
    let fake = Arc::new(FakeEngine::new(FakeScript::default()));
    let stall = StallRecorder::open(dir.path()).unwrap();
    let host = Host::open(opts, store, fake, stall).unwrap();
    let card = create_thread(
        &host,
        None,
        NewThread {
            project_id: Some(ProjectId::new("proj-alpha")),
            kind: ThreadKind::User,
            side_chat_of: None,
            title: "Parent thread".into(),
            bot_id: None,
            parent: None,
            launched_by: None,
            engine: EngineConfig {
                additional_workspace_roots: None,
                interaction_mode: None,
                provider_instance_id: "codex".into(),
                model_selection: ModelSelection {
                    instance_id: "codex".into(),
                    model: "gpt-5.3-codex".into(),
                    options: None,
                },
                runtime_mode: RuntimeMode::Auto,
                cwd: dir.path().display().to_string(),
            },
            bot_work_kind: None,
        },
    )
    .unwrap();
    let run_id = RunId::new("run_parent_1");
    host.runtime_update(&card.id, |rt| {
        rt.kind = Some(ThreadKind::User);
        rt.active_run = Some(run_id.clone());
        rt.session_alive = true;
        rt.process_generation = 1;
    });
    let caller = Caller {
        process_generation: 1,
        thread_id: card.id.clone(),
        run_id,
        kind: ThreadKind::User,
    };
    (dir, host, card.id, caller)
}

#[tokio::test]
async fn thread_turn_diff_reads_checkpoints_and_enforces_access_and_budget() {
    // Windows sets USERPROFILE, not HOME.
    let scratch = goat2_engine_api::install_lock::user_home()
        .expect("user home")
        .join(".cache/goat2/scratch/l4/turn-diff");
    std::fs::create_dir_all(&scratch).unwrap();
    let (dir, host, id, caller) = make_host_in(tempfile::tempdir_in(&scratch).unwrap());
    let empty = crate::api::ThreadTurnDiffArgs {
        host: None,
        thread_id: id.clone(),
        from_turn_count: 0,
        to_turn_count: 0,
        ignore_whitespace: None,
    };
    assert!(host.mcp().thread_turn_diff(&caller, empty).await.is_ok());
    let git = |args: &[&str]| {
        let out = goat2_host_testkit::git()
            .current_dir(dir.path())
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    git(&["init", "-q"]);
    git(&["config", "user.email", "test@example.invalid"]);
    git(&["config", "user.name", "Test"]);
    let commit = |turn: u32, content: &str| {
        std::fs::write(dir.path().join("file.txt"), content).unwrap();
        git(&["add", "file.txt"]);
        let message = if turn == 0 {
            "checkpoint".to_owned()
        } else {
            format!("checkpoint\n\nGOAT-Start-Turn: {}", turn - 1)
        };
        git(&["commit", "-q", "-m", &message]);
        let reference = crate::checkpoint::diff::checkpoint_ref(id.as_str(), turn);
        git(&["update-ref", &reference, "HEAD"]);
    };
    commit(0, "before\n");
    commit(1, "after\n");
    commit(
        2,
        &format!("after\n{}", "quote \" and café\n".repeat(30000)),
    );
    let args = |thread: &ThreadId, from: u32, to: u32| crate::api::ThreadTurnDiffArgs {
        host: None,
        thread_id: thread.clone(),
        from_turn_count: from,
        to_turn_count: to,
        ignore_whitespace: None,
    };
    let SurfaceResult::Ok { value, .. } =
        host.mcp().thread_turn_diff(&caller, args(&id, 0, 1)).await
    else {
        panic!("diff failed")
    };
    assert!(value["diff"].as_str().unwrap().contains("-before\n+after"));
    assert_eq!(value["truncated"], false);
    let SurfaceResult::Ok { value, .. } =
        host.mcp().thread_turn_diff(&caller, args(&id, 1, 2)).await
    else {
        panic!("large diff failed")
    };
    assert_eq!(value["truncated"], true);
    assert!(serde_json::to_vec(&value).unwrap().len() <= 256 * 1024);
    assert!(
        host.mcp()
            .thread_turn_diff(&caller, args(&id, 2, 1))
            .await
            .is_error()
    );
    assert!(
        host.mcp()
            .thread_turn_diff(&caller, args(&id, 0, 3))
            .await
            .is_error()
    );
    let other = make_top_level(&host, &dir, "other", None);
    // Any local thread is readable (docs/lanes/MCP-T3.md section 1, GOAT 1 parity).
    let other_diff = host
        .mcp()
        .thread_turn_diff(&caller, args(&other, 0, 0))
        .await;
    assert!(
        other_diff
            .error()
            .is_none_or(|e| e.reason != "not_your_child")
    );
    assert!(
        host.mcp()
            .thread_turn_diff(&caller, args(&ThreadId::new("remote-only"), 0, 0))
            .await
            .is_error()
    );
    // `host` names the machine that owns the thread (remote host MCP parity Slice 2); the MCP
    // router sends a peer's to it before this handler runs.
    let routed = serde_json::from_value::<crate::api::ThreadTurnDiffArgs>(json!({
        "threadId": id, "fromTurnCount": 0, "toTurnCount": 1, "host": "remote"
    }))
    .unwrap();
    assert_eq!(routed.host.as_deref(), Some("remote"));
}

fn make_child(
    host: &Host,
    dir: &tempfile::TempDir,
    parent_id: &ThreadId,
    title: &str,
    project_id: Option<ProjectId>,
) -> ThreadId {
    create_thread(
        host,
        None,
        NewThread {
            project_id,
            kind: ThreadKind::Worker,
            side_chat_of: None,
            title: title.into(),
            bot_id: None,
            parent: Some(ParentRef {
                thread_id: parent_id.clone(),
                by_item_id: ItemId::new("item_child"),
                wake_policy: Default::default(),
            }),
            launched_by: None,
            engine: EngineConfig {
                additional_workspace_roots: None,
                interaction_mode: None,
                provider_instance_id: "codex".into(),
                model_selection: ModelSelection {
                    instance_id: "codex".into(),
                    model: "gpt-5.3-codex".into(),
                    options: None,
                },
                runtime_mode: RuntimeMode::Auto,
                cwd: dir.path().display().to_string(),
            },
            bot_work_kind: None,
        },
    )
    .unwrap()
    .id
}

fn make_top_level(
    host: &Host,
    dir: &tempfile::TempDir,
    title: &str,
    project_id: Option<ProjectId>,
) -> ThreadId {
    create_thread(
        host,
        None,
        NewThread {
            project_id,
            kind: ThreadKind::User,
            side_chat_of: None,
            title: title.into(),
            bot_id: None,
            parent: None,
            launched_by: None,
            engine: EngineConfig {
                additional_workspace_roots: None,
                interaction_mode: None,
                provider_instance_id: "codex".into(),
                model_selection: ModelSelection {
                    instance_id: "codex".into(),
                    model: "gpt-5.3-codex".into(),
                    options: None,
                },
                runtime_mode: RuntimeMode::Auto,
                cwd: dir.path().display().to_string(),
            },
            bot_work_kind: None,
        },
    )
    .unwrap()
    .id
}

#[tokio::test]
async fn thread_send_accepts_message_alias_and_returns_message_id_and_run_id() {
    let (dir, host, parent_id, caller) = make_host();
    let child_id = make_child(&host, &dir, &parent_id, "Worker A", None);

    let args: ThreadSendArgs = serde_json::from_value(json!({
        "threadId": child_id,
        "message": "Run tests via GOAT 1 alias",
        "clientRequestId": "send-alias-1"
    }))
    .expect("message alias should decode into ThreadSendArgs");
    assert_eq!(args.text, "Run tests via GOAT 1 alias");
    let serialized = serde_json::to_value(&args).unwrap();
    assert!(serialized.get("text").is_some());
    assert!(serialized.get("message").is_none());

    let SurfaceResult::Ok { value, .. } = host.mcp().thread_send(&caller, args.clone()).await
    else {
        panic!("thread_send failed");
    };
    assert_eq!(value["threadId"], child_id.as_str());
    assert_eq!(value["messageId"], value["inputId"]);
    assert_eq!(value["runId"], value["steeredInto"]);
    assert!(value["inputId"].is_string());

    let SurfaceResult::Ok { value: retry, .. } = host.mcp().thread_send(&caller, args).await else {
        panic!("keyed retry failed");
    };
    assert_eq!(retry["inputId"], value["inputId"]);
    assert_eq!(retry["deduplicated"], true);
    let lines = host.store().read_after(&parent_id, 0).unwrap();
    let starts: Vec<_> = lines
        .iter()
        .filter_map(|line| match &line.event {
            LogEvent::ChildStarted(start) if start.child_thread_id == child_id => Some(start),
            _ => None,
        })
        .collect();
    assert_eq!(starts.len(), 1);
    assert_eq!(starts[0].task, "Run tests via GOAT 1 alias");

    host.shutdown().await;
}

async fn escalation_fixture() -> (tempfile::TempDir, Host, ThreadId, ThreadId, Caller, String) {
    let (dir, host, sender, caller) = make_host();
    let recipient = create_thread(
        &host,
        None,
        NewThread {
            project_id: None,
            kind: ThreadKind::User,
            side_chat_of: None,
            title: "recipient".into(),
            bot_id: None,
            parent: None,
            launched_by: None,
            engine: EngineConfig {
                additional_workspace_roots: None,
                interaction_mode: None,
                provider_instance_id: "codex".into(),
                model_selection: ModelSelection {
                    instance_id: "codex".into(),
                    model: "gpt-5".into(),
                    options: None,
                },
                runtime_mode: RuntimeMode::Auto,
                cwd: dir.path().display().to_string(),
            },
            bot_work_kind: None,
        },
    )
    .unwrap()
    .id;
    let input: goat2_contracts::InputAccepted = serde_json::from_value(json!({
        "inputId":"human-input", "from":{"kind":"user"}, "mode":"followup",
        "text":"please send", "clientRequestId":"human-input"
    }))
    .unwrap();
    host.append(
        &sender,
        vec![
            LogEvent::ThreadChanged(Box::new(goat2_contracts::ThreadChanged {
                runtime_mode: Some(RuntimeMode::ApprovalRequired),
                ..Default::default()
            })),
            LogEvent::InputAccepted(input),
            LogEvent::RunStarted(goat2_contracts::RunStarted {
                run_id: caller.run_id.clone(),
                input_ids: vec![goat2_contracts::InputId::new("human-input")],
                generation: 1,
                engine_ref: None,
            }),
        ],
    )
    .unwrap();
    let args: ThreadSendArgs =
        serde_json::from_value(json!({"threadId":recipient,"text":"approval message"})).unwrap();
    let result = host.mcp().thread_send(&caller, args).await;
    let SurfaceResult::NeedsHuman { handoff, next, .. } = result else {
        panic!("interactive escalation must open a human approval: {result:?}");
    };
    assert!(next.is_none());
    let Some(crate::api::HandoffApproval::Message {
        request_id,
        approval_digest,
    }) = handoff.approval.as_deref()
    else {
        panic!("approval binding: {handoff:?}");
    };
    assert_eq!(*request_id, handoff.handoff_id);
    assert_eq!(
        Some(approval_digest.as_str()),
        handoff.handoff_id.strip_prefix("escalation_")
    );
    let fold = host.store().fold(&sender).unwrap();
    assert!(fold.open_requests.iter().any(|request| {
        request.request_id.as_str() == handoff.handoff_id
            && request.kind == goat2_contracts::RequestKind::Approval
    }));
    (dir, host, sender, recipient, caller, handoff.handoff_id)
}

async fn resolve_escalation(
    host: &Host,
    sender: &ThreadId,
    request: &str,
    outcome: &str,
    key: &str,
) -> crate::api::CommandReply {
    use crate::api::WsHost;
    let frame = serde_json::from_value(json!({"type":"resolve_request", "reqId":key, "clientRequestId":key, "threadId":sender, "requestId":request, "outcome":outcome})).unwrap();
    host.command_from_connection(1, Arc::new(std::sync::atomic::AtomicBool::new(true)), frame)
        .await
}

fn delivered(host: &Host, recipient: &ThreadId) -> usize {
    host.store().read_after(recipient, 0).unwrap().iter().filter(|line| matches!(&line.event, LogEvent::InputAccepted(input) if input.text == "approval message")).count()
}

#[tokio::test]
async fn sota7a_approval_request_never_persists_message_text() {
    let (_dir, host, sender, _recipient, _caller, request) = escalation_fixture().await;
    let log = host.store().read_after(&sender, 0).unwrap();
    let opened = log
        .iter()
        .find_map(|line| match &line.event {
            LogEvent::RequestOpened(opened) if opened.request_id.as_str() == request => {
                Some(opened)
            }
            _ => None,
        })
        .unwrap();
    let serialized = serde_json::to_string(opened).unwrap();
    assert!(
        !serialized.contains("approval message"),
        "approval request leaked the message body"
    );
    assert!(
        !serde_json::to_string(&log)
            .unwrap()
            .contains("approval message"),
        "the sender log leaked the pending message body"
    );
    assert!(serialized.contains("Message SHA-256"));
    assert!(serialized.contains("Message length:"));
    resolve_escalation(&host, &sender, &request, "decline", "privacy-decline")
        .await
        .unwrap();
    let declined_log = host.store().read_after(&sender, 0).unwrap();
    assert!(
        !serde_json::to_string(&declined_log)
            .unwrap()
            .contains("approval message"),
        "the declined request left message text in the log"
    );
    host.shutdown().await;
}

#[tokio::test]
async fn sota7a_chats_disabled_never_opens_escalation_approval() {
    use goat2_contracts::bot::BotSessionCapabilities as Caps;
    let (_dir, host, _sender, recipient, _caller, _request) = escalation_fixture().await;
    let bot = crate::bot::registry::create_bot(
        &host,
        "no chats".into(),
        "test".into(),
        goat2_contracts::BotFace {
            shape: "circle".into(),
            color: "blue".into(),
            goat: false,
            image_url: None,
            image_crop: None,
        },
        ModelSelection {
            instance_id: "codex".into(),
            model: "gpt-5".into(),
            options: None,
        },
        goat2_contracts::BotRole::Member,
    )
    .unwrap();
    crate::bot::registry::update_bot(&host, &bot.bot_id, |profile| {
        profile.capabilities = Some(Caps {
            chats: false,
            ..Caps::PERSONAL_CAPABILITIES
        });
    })
    .unwrap();
    let thread = bot.session_thread_id;
    let run_id = RunId::new("no-chats-run");
    let input: goat2_contracts::InputAccepted = serde_json::from_value(json!({
        "inputId":"no-chats-human", "from":{"kind":"user"}, "mode":"followup",
        "text":"please send", "clientRequestId":"no-chats-human"
    }))
    .unwrap();
    host.append(
        &thread,
        vec![
            LogEvent::ThreadChanged(Box::new(goat2_contracts::ThreadChanged {
                runtime_mode: Some(RuntimeMode::ApprovalRequired),
                ..Default::default()
            })),
            LogEvent::InputAccepted(input),
            LogEvent::RunStarted(goat2_contracts::RunStarted {
                run_id: run_id.clone(),
                input_ids: vec![goat2_contracts::InputId::new("no-chats-human")],
                generation: 1,
                engine_ref: None,
            }),
        ],
    )
    .unwrap();
    host.runtime_update(&thread, |rt| {
        rt.kind = Some(ThreadKind::Bot);
        rt.active_run = Some(run_id.clone());
        rt.process_generation = 1;
        rt.session_alive = true;
    });
    let caller = Caller {
        thread_id: thread.clone(),
        run_id,
        process_generation: 1,
        kind: ThreadKind::Bot,
    };
    let args: ThreadSendArgs =
        serde_json::from_value(json!({"threadId":recipient,"text":"hello"})).unwrap();
    let result = host.mcp().thread_send(&caller, args).await;
    assert_eq!(
        result.error().map(|e| e.reason.as_str()),
        Some("capability_denied")
    );
    assert!(
        !host
            .store()
            .fold(&thread)
            .unwrap()
            .open_requests
            .iter()
            .any(|r| r.kind == goat2_contracts::RequestKind::Approval)
    );
    host.shutdown().await;
}

#[tokio::test]
async fn interactive_escalation_opens_human_approval() {
    let (_dir, host, _sender, recipient, caller, request) = escalation_fixture().await;
    assert_eq!(delivered(&host, &recipient), 0);
    let args: ThreadSendArgs =
        serde_json::from_value(json!({"threadId":recipient,"text":"approval message"})).unwrap();
    let SurfaceResult::NeedsHuman { handoff, .. } = host.mcp().thread_send(&caller, args).await
    else {
        panic!("deduplicated request should remain pending")
    };
    assert_eq!(handoff.handoff_id, request);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let path = _dir.path().join("bot/pending_escalations").join(format!(
            "{}.json",
            request.strip_prefix("escalation_").unwrap()
        ));
        assert_eq!(
            std::fs::metadata(path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    host.shutdown().await;
}

#[tokio::test]
async fn escalation_person_approval_delivers_once_and_replay_is_refused() {
    let (_dir, host, sender, recipient, _caller, request) = escalation_fixture().await;
    resolve_escalation(&host, &sender, &request, "accept", "approve-one")
        .await
        .unwrap();
    assert_eq!(delivered(&host, &recipient), 1);
    assert!(
        resolve_escalation(&host, &sender, &request, "accept", "approve-one")
            .await
            .is_err()
    );
    assert!(
        resolve_escalation(&host, &sender, &request, "accept", "approve-two")
            .await
            .is_err()
    );
    assert_eq!(delivered(&host, &recipient), 1);
    host.shutdown().await;
}

#[tokio::test]
async fn escalation_agent_resolution_is_refused() {
    let (_dir, host, sender, recipient, _caller, request) = escalation_fixture().await;
    let resolution = super::super::actor::Resolution {
        request_id: goat2_contracts::RequestId::new(request.clone()),
        outcome: goat2_contracts::RequestOutcome::Accept,
        option_id: None,
        text: None,
        answers: None,
        answered_by: Some("agent".into()),
    };
    let result = super::super::commands::ask(&host, &sender, |tx| {
        super::super::actor::Msg::Resolve(resolution, tx)
    })
    .await;
    assert!(result.is_err());
    let resolution = super::super::actor::Resolution {
        request_id: goat2_contracts::RequestId::new(request.clone()),
        outcome: goat2_contracts::RequestOutcome::Accept,
        option_id: None,
        text: None,
        answers: None,
        answered_by: None,
    };
    let result = super::super::commands::ask(&host, &sender, |tx| {
        super::super::actor::Msg::ResolveWithCeiling(resolution, RuntimeMode::FullAccess, tx)
    })
    .await;
    assert!(
        result.is_err(),
        "an MCP resolver cannot impersonate a person"
    );
    use crate::api::WsHost;
    let frame = serde_json::from_value(json!({"type":"resolve_request", "reqId":"outside", "clientRequestId":"outside", "threadId":sender, "requestId":request, "outcome":"accept"})).unwrap();
    assert!(
        host.command(frame).await.is_err(),
        "an outside caller must not impersonate the person"
    );
    assert_eq!(delivered(&host, &recipient), 0);
    host.shutdown().await;
}

#[tokio::test]
async fn escalation_digest_cannot_overwrite_another_senders_pending_message() {
    let (dir, host, sender, recipient, caller, request) = escalation_fixture().await;
    let other = make_top_level(&host, &dir, "other sender", None);
    let other_caller = Caller {
        thread_id: other,
        ..caller
    };
    let digest = request.strip_prefix("escalation_").unwrap().to_string();
    let result = crate::bot::escalation::open(
        &host,
        &other_caller,
        &recipient,
        "approval message",
        None,
        vec!["runtimeMode".into()],
        digest,
    );
    assert!(result.is_err());
    let pending =
        crate::bot::escalation::load(&host, &goat2_contracts::RequestId::new(request)).unwrap();
    assert_eq!(pending.sender, sender);
    host.shutdown().await;
}

#[tokio::test]
async fn escalation_decline_does_not_deliver() {
    let (_dir, host, sender, recipient, _caller, request) = escalation_fixture().await;
    resolve_escalation(&host, &sender, &request, "decline", "decline")
        .await
        .unwrap();
    assert_eq!(delivered(&host, &recipient), 0);
    assert!(
        resolve_escalation(&host, &sender, &request, "accept", "after-decline")
            .await
            .is_err()
    );
    host.shutdown().await;
}

#[tokio::test]
async fn escalation_widened_recipient_requires_new_approval() {
    let (_dir, host, sender, recipient, caller, request) = escalation_fixture().await;
    host.append(
        &recipient,
        vec![LogEvent::ThreadChanged(Box::new(
            goat2_contracts::ThreadChanged {
                runtime_mode: Some(RuntimeMode::FullAccess),
                ..Default::default()
            },
        ))],
    )
    .unwrap();
    assert!(
        resolve_escalation(&host, &sender, &request, "accept", "widened")
            .await
            .is_err()
    );
    assert_eq!(delivered(&host, &recipient), 0);
    // This fixture records a person-started run without a real engine turn. Let the sender
    // actor finish its resolution message, then restore that simulated run for the retry.
    tokio::time::timeout(std::time::Duration::from_secs(2), async {
        loop {
            if host
                .runtime_of(&sender)
                .is_none_or(|runtime| runtime.active_run.is_none())
            {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    host.runtime_update(&sender, |runtime| {
        runtime.kind = Some(ThreadKind::User);
        runtime.active_run = Some(caller.run_id.clone());
        runtime.process_generation = caller.process_generation;
        runtime.session_alive = true;
    });
    let args: ThreadSendArgs =
        serde_json::from_value(json!({"threadId":recipient,"text":"approval message"})).unwrap();
    let result = host.mcp().thread_send(&caller, args).await;
    let SurfaceResult::NeedsHuman { handoff, .. } = result else {
        panic!("the changed policy must permit a fresh approval: {result:?}")
    };
    assert_ne!(handoff.handoff_id, request);
    assert!(
        resolve_escalation(&host, &sender, &request, "accept", "old-card")
            .await
            .is_err()
    );
    assert_eq!(delivered(&host, &recipient), 0);
    resolve_escalation(
        &host,
        &sender,
        &handoff.handoff_id,
        "accept",
        "fresh-approval",
    )
    .await
    .unwrap();
    assert_eq!(delivered(&host, &recipient), 1);
    host.shutdown().await;
}

#[tokio::test]
async fn escalation_recipient_capability_widening_is_rechecked_at_admission() {
    use goat2_contracts::bot::BotSessionCapabilities as Caps;
    let (_dir, host, sender, _recipient, caller, _request) = escalation_fixture().await;
    let bot = crate::bot::registry::create_bot(
        &host,
        "approval recipient".into(),
        "test".into(),
        goat2_contracts::BotFace {
            shape: "circle".into(),
            color: "blue".into(),
            goat: false,
            image_url: None,
            image_crop: None,
        },
        ModelSelection {
            instance_id: "codex".into(),
            model: "gpt-5".into(),
            options: None,
        },
        goat2_contracts::BotRole::Member,
    )
    .unwrap();
    crate::bot::registry::update_bot(&host, &bot.bot_id, |profile| {
        profile.capabilities = Some(Caps {
            personal_memory: false,
            ..Caps::PERSONAL_CAPABILITIES
        });
    })
    .unwrap();
    let recipient = bot.session_thread_id;
    host.append(
        &recipient,
        vec![LogEvent::ThreadChanged(Box::new(
            goat2_contracts::ThreadChanged {
                runtime_mode: Some(RuntimeMode::Auto),
                ..Default::default()
            },
        ))],
    )
    .unwrap();
    let args: ThreadSendArgs =
        serde_json::from_value(json!({"threadId":recipient,"text":"approval message"})).unwrap();
    let SurfaceResult::NeedsHuman { handoff, .. } = host.mcp().thread_send(&caller, args).await
    else {
        panic!("approval was not opened")
    };
    let pending =
        crate::bot::escalation::load(&host, &goat2_contracts::RequestId::new(handoff.handoff_id))
            .unwrap();
    assert!(crate::bot::escalation::valid_now(&host, &pending));
    crate::bot::registry::update_bot(&host, &bot.bot_id, |profile| {
        profile.capabilities = Some(Caps::PERSONAL_CAPABILITIES)
    })
    .unwrap();
    let input = super::super::actor::NewInput {
        caller_run: None,
        from: goat2_contracts::InputSource::System,
        created_by: Some(goat2_contracts::Actor::Agent),
        sender_thread_id: Some(sender),
        creation_source: Some(goat2_contracts::CreationSource::Mcp),
        text: pending.text.clone(),
        attachments: vec![],
        context_records: vec![],
        mode: Some(goat2_contracts::InputMode::Steer),
        client_request_id: format!("approved-escalation:{}", pending.digest),
        kind: None,
        source: None,
        request_hash: None,
        target_boundary: None,
        model_override: None,
        quoted_message: None,
        trigger: None,
    };
    let grant = crate::bot::escalation::grant(&pending.digest);
    let result = super::super::commands::ask(&host, &recipient, |tx| {
        super::super::actor::Msg::ApprovedInput(
            Box::new(super::super::actor::ApprovedDelivery {
                input,
                pending: Box::new(pending),
                grant,
            }),
            tx,
        )
    })
    .await;
    assert!(
        result.is_err(),
        "recipient capability widening must invalidate the grant"
    );
    assert_eq!(delivered(&host, &recipient), 0);
    host.shutdown().await;
}

#[tokio::test]
async fn escalation_admission_rechecks_policy_after_approval_precheck() {
    let (_dir, host, sender, recipient, _caller, request) = escalation_fixture().await;
    let pending =
        crate::bot::escalation::load(&host, &goat2_contracts::RequestId::new(request)).unwrap();
    assert!(crate::bot::escalation::valid_now(&host, &pending));
    host.append(
        &recipient,
        vec![LogEvent::ThreadChanged(Box::new(
            goat2_contracts::ThreadChanged {
                runtime_mode: Some(RuntimeMode::FullAccess),
                ..Default::default()
            },
        ))],
    )
    .unwrap();
    let input = super::super::actor::NewInput {
        caller_run: None,
        from: goat2_contracts::InputSource::System,
        created_by: Some(goat2_contracts::Actor::Agent),
        sender_thread_id: Some(sender),
        creation_source: Some(goat2_contracts::CreationSource::Mcp),
        text: pending.text.clone(),
        attachments: vec![],
        context_records: vec![],
        mode: Some(goat2_contracts::InputMode::Steer),
        client_request_id: format!("approved-escalation:{}", pending.digest),
        kind: None,
        source: None,
        request_hash: None,
        target_boundary: None,
        model_override: None,
        quoted_message: None,
        trigger: None,
    };
    let grant = crate::bot::escalation::grant(&pending.digest);
    let result = super::super::commands::ask(&host, &recipient, |tx| {
        super::super::actor::Msg::ApprovedInput(
            Box::new(super::super::actor::ApprovedDelivery {
                input,
                pending: Box::new(pending),
                grant,
            }),
            tx,
        )
    })
    .await;
    assert!(
        result.is_err(),
        "the actor must refuse policy changes after precheck"
    );
    assert_eq!(delivered(&host, &recipient), 0);
    host.shutdown().await;
}

#[tokio::test]
async fn escalation_consumed_grant_cannot_deliver() {
    let (_dir, host, sender, recipient, _caller, request) = escalation_fixture().await;
    let pending =
        crate::bot::escalation::load(&host, &goat2_contracts::RequestId::new(request)).unwrap();
    let grant = crate::bot::escalation::grant(&pending.digest);
    assert!(crate::bot::escalation::consume_grant(
        &grant,
        &pending.digest
    ));
    let input = super::super::actor::NewInput {
        caller_run: None,
        from: goat2_contracts::InputSource::System,
        created_by: Some(goat2_contracts::Actor::Agent),
        sender_thread_id: Some(sender),
        creation_source: Some(goat2_contracts::CreationSource::Mcp),
        text: pending.text.clone(),
        attachments: vec![],
        context_records: vec![],
        mode: Some(goat2_contracts::InputMode::Steer),
        client_request_id: format!("approved-escalation:{}", pending.digest),
        kind: None,
        source: None,
        request_hash: None,
        target_boundary: None,
        model_override: None,
        quoted_message: None,
        trigger: None,
    };
    let result = super::super::commands::ask(&host, &recipient, |tx| {
        super::super::actor::Msg::ApprovedInput(
            Box::new(super::super::actor::ApprovedDelivery {
                input,
                pending: Box::new(pending),
                grant,
            }),
            tx,
        )
    })
    .await;
    assert!(result.is_err());
    assert_eq!(delivered(&host, &recipient), 0);
    host.shutdown().await;
}

#[tokio::test]
async fn escalation_recovers_when_delivery_precedes_resolution() {
    let (_dir, host, sender, recipient, _caller, request) = escalation_fixture().await;
    let pending =
        crate::bot::escalation::load(&host, &goat2_contracts::RequestId::new(request.clone()))
            .unwrap();
    let input = super::super::actor::NewInput {
        caller_run: None,
        from: goat2_contracts::InputSource::System,
        created_by: Some(goat2_contracts::Actor::Agent),
        sender_thread_id: Some(sender.clone()),
        creation_source: Some(goat2_contracts::CreationSource::Mcp),
        text: pending.text.clone(),
        attachments: vec![],
        context_records: vec![],
        mode: Some(goat2_contracts::InputMode::Steer),
        client_request_id: format!("approved-escalation:{}", pending.digest),
        kind: None,
        source: None,
        request_hash: None,
        target_boundary: None,
        model_override: None,
        quoted_message: None,
        trigger: None,
    };
    let grant = crate::bot::escalation::grant(&pending.digest);
    super::super::commands::ask(&host, &recipient, |tx| {
        super::super::actor::Msg::ApprovedInput(
            Box::new(super::super::actor::ApprovedDelivery {
                input,
                pending: Box::new(pending),
                grant,
            }),
            tx,
        )
    })
    .await
    .unwrap();
    assert_eq!(delivered(&host, &recipient), 1);
    resolve_escalation(&host, &sender, &request, "accept", "recover-approved")
        .await
        .unwrap();
    assert_eq!(delivered(&host, &recipient), 1);
    host.shutdown().await;
}

#[tokio::test]
async fn escalation_expiration_closes_request_and_removes_body() {
    let (dir, host, sender, recipient, _caller, request) = escalation_fixture().await;
    let id = goat2_contracts::RequestId::new(request.clone());
    let mut opened = host
        .store()
        .fold(&sender)
        .unwrap()
        .open_requests
        .into_iter()
        .find(|r| r.request_id == id)
        .unwrap();
    opened.expires_at = Some("2000-01-01T00:00:00Z".into());
    host.append(
        &sender,
        vec![
            LogEvent::RequestResolved(goat2_contracts::RequestResolved {
                request_id: id.clone(),
                outcome: goat2_contracts::RequestOutcome::Cancel,
                option_id: None,
                text: None,
                answers: None,
            }),
            LogEvent::RequestOpened(opened),
        ],
    )
    .unwrap();
    let path = dir.path().join("bot/pending_escalations").join(format!(
        "{}.json",
        request.strip_prefix("escalation_").unwrap()
    ));
    let mut pending: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    pending["expires_ms"] = json!(1);
    std::fs::write(&path, serde_json::to_vec(&pending).unwrap()).unwrap();
    crate::bot::escalation::sweep(&host).await;
    assert!(!path.exists());
    assert!(
        !host
            .store()
            .fold(&sender)
            .unwrap()
            .open_requests
            .iter()
            .any(|r| r.request_id == id)
    );
    assert_eq!(delivered(&host, &recipient), 0);
    host.shutdown().await;
}

#[tokio::test]
async fn escalation_approval_survives_host_restart() {
    let (dir, host, sender, recipient, _caller, request) = escalation_fixture().await;
    host.shutdown().await;
    drop(host);
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let reopened = Host::open(
        HostOptions::new(
            dir.path().to_path_buf(),
            1,
            "ui-token".into(),
            dir.path().display().to_string(),
        ),
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    reopened.set_mcp_url("http://127.0.0.1:1/mcp".into());
    reopened.start(&[]).await.unwrap();
    resolve_escalation(&reopened, &sender, &request, "accept", "restart-approve")
        .await
        .unwrap();
    assert_eq!(delivered(&reopened, &recipient), 1);
    reopened.shutdown().await;
}

#[tokio::test]
async fn isolated_bot_cannot_send_to_personal_bot() {
    let (_dir, host, _, _) = make_host();
    let face = goat2_contracts::BotFace {
        shape: "circle".into(),
        color: "blue".into(),
        goat: false,
        image_url: None,
        image_crop: None,
    };
    let model = ModelSelection {
        instance_id: "codex".into(),
        model: "gpt-5".into(),
        options: None,
    };
    let main = crate::bot::registry::create_bot(
        &host,
        "main".into(),
        "test".into(),
        face.clone(),
        model.clone(),
        goat2_contracts::BotRole::Main,
    )
    .unwrap();
    let isolated = crate::bot::registry::create_bot(
        &host,
        "isolated".into(),
        "test".into(),
        face.clone(),
        model.clone(),
        goat2_contracts::BotRole::Member,
    )
    .unwrap();
    crate::bot::registry::update_bot(&host, &isolated.bot_id, |b| {
        b.capabilities =
            Some(goat2_contracts::bot::BotSessionCapabilities::NO_PERSONAL_CAPABILITIES)
    })
    .unwrap();
    let run_id = RunId::new("run_isolated");
    host.runtime_update(&isolated.session_thread_id, |rt| {
        rt.kind = Some(ThreadKind::Bot);
        rt.active_run = Some(run_id.clone());
        rt.process_generation = 1;
        rt.session_alive = true;
    });
    let caller = Caller {
        thread_id: isolated.session_thread_id,
        run_id,
        process_generation: 1,
        kind: ThreadKind::Bot,
    };
    let args: ThreadSendArgs =
        serde_json::from_value(json!({"threadId": main.session_thread_id, "text":"hello"}))
            .unwrap();
    let result = host.mcp().thread_send(&caller, args).await;
    assert_eq!(
        result.error().map(|e| e.reason.as_str()),
        Some("cross_context_capability_denied")
    );
    let sibling = crate::bot::registry::create_bot(
        &host,
        "other isolated".into(),
        "test".into(),
        face,
        model,
        goat2_contracts::BotRole::Member,
    )
    .unwrap();
    crate::bot::registry::update_bot(&host, &sibling.bot_id, |bot| {
        bot.capabilities =
            Some(goat2_contracts::bot::BotSessionCapabilities::NO_PERSONAL_CAPABILITIES);
    })
    .unwrap();
    let args: ThreadSendArgs =
        serde_json::from_value(json!({"threadId": sibling.session_thread_id, "text":"hello"}))
            .unwrap();
    let chat = host.mcp().thread_send(&caller, args).await;
    assert_eq!(
        chat.error().map(|e| e.reason.as_str()),
        Some("capability_denied")
    );
    let memory = host
        .mcp()
        .memory_status(&caller, crate::api::MemoryStatusArgs {})
        .await;
    assert!(memory.is_ok());
    let scope = super::caller_bot_memory_scope(&host, &caller);
    assert!(scope.exclude_shared_memory);
    assert!(
        crate::memory::access::authorize_bot_path(&caller.thread_id, &scope, "USER.md").is_err()
    );
    let read_args: ThreadReadArgs =
        serde_json::from_value(json!({"threadId": main.session_thread_id})).unwrap();
    let read = host.mcp().thread_read(&caller, read_args).await;
    assert_eq!(
        read.error().map(|e| e.reason.as_str()),
        Some("capability_denied")
    );
    let remote_list = host
        .mcp()
        .thread_list(
            &caller,
            ThreadListArgs {
                host: Some("peer".into()),
                ..Default::default()
            },
        )
        .await;
    assert_eq!(
        remote_list.error().map(|error| error.reason.as_str()),
        Some("capability_denied")
    );
    let replies = host
        .mcp()
        .thread_replies_read(&caller, main.session_thread_id.clone())
        .await;
    assert_eq!(
        replies.error().map(|e| e.reason.as_str()),
        Some("capability_denied")
    );
    assert_eq!(
        host.mcp()
            .thread_replies_watch(&caller, &main.session_thread_id)
            .err()
            .map(|e| e.reason),
        Some("capability_denied".into())
    );
    let wait: ThreadWaitArgs =
        serde_json::from_value(json!({"threadId": main.session_thread_id, "returnReply": true}))
            .unwrap();
    let waited = host.mcp().thread_wait(&caller, wait).await;
    assert_eq!(
        waited.error().map(|e| e.reason.as_str()),
        Some("capability_denied")
    );
    let diff: crate::api::ThreadTurnDiffArgs = serde_json::from_value(
        json!({"threadId": main.session_thread_id, "fromTurnCount": 0, "toTurnCount": 0}),
    )
    .unwrap();
    let diff = host.mcp().thread_turn_diff(&caller, diff).await;
    assert_eq!(
        diff.error().map(|e| e.reason.as_str()),
        Some("capability_denied")
    );
    for (path, args) in [
        ("skill.list", json!({"scope":"global"})),
        ("secret.list", json!({})),
        (
            "secret.locate_peer_vault",
            json!({"origin": "https://a.example"}),
        ),
        (
            "secret.fetch",
            json!({"secret":"K", "url":"https://api.example.com/", "headers":{"Authorization":"Bearer {{secret}}"}}),
        ),
    ] {
        let result = crate::mcp::control_extended::handle_host(&host, &caller, path, args)
            .await
            .unwrap();
        assert_eq!(
            result.error().map(|e| e.reason.as_str()),
            Some("capability_denied")
        );
    }
    let builtins = crate::mcp::control_extended::handle_host(
        &host,
        &caller,
        "skill.list",
        json!({"scope":"built_in"}),
    )
    .await
    .unwrap();
    assert!(builtins.is_ok());
    use crate::api::WsHost;
    let frame = serde_json::from_value(json!({
        "type":"send_input", "reqId":"context-check", "clientRequestId":"context-check",
        "threadId":caller.thread_id, "text":"hello", "mode":"followup",
        "contextRecords":[{"kind":"tab","mentionId":"tab-check","tabId":"tab-check"}]
    }))
    .unwrap();
    let refused = host.command(frame).await.unwrap_err();
    assert!(refused.message.contains("cannot receive personal context"));
    host.shutdown().await;
}

#[tokio::test]
async fn recipient_rechecks_capabilities_after_precheck() {
    use crate::bot::capabilities::{EscalationVerdict, evaluate_message_escalation};
    use crate::core::actor::{Msg, NewInput};
    use crate::core::commands::ask;
    use goat2_contracts::bot::BotSessionCapabilities as Caps;
    use goat2_contracts::{InputMode, InputSource};
    let (_dir, host, _, _) = make_host();
    let face = goat2_contracts::BotFace {
        shape: "circle".into(),
        color: "blue".into(),
        goat: false,
        image_url: None,
        image_crop: None,
    };
    let model = ModelSelection {
        instance_id: "codex".into(),
        model: "gpt-5".into(),
        options: None,
    };
    let sender = crate::bot::registry::create_bot(
        &host,
        "sender".into(),
        "test".into(),
        face.clone(),
        model.clone(),
        goat2_contracts::BotRole::Member,
    )
    .unwrap();
    let recipient = crate::bot::registry::create_bot(
        &host,
        "recipient".into(),
        "test".into(),
        face,
        model,
        goat2_contracts::BotRole::Main,
    )
    .unwrap();
    let sender_card = host.store().card(&sender.session_thread_id).unwrap();
    let recipient_card = host.store().card(&recipient.session_thread_id).unwrap();
    let run = RunId::new("race-run");
    assert_eq!(
        evaluate_message_escalation(
            &sender_card,
            &recipient_card,
            &run,
            "hello",
            Caps::PERSONAL_CAPABILITIES,
            Caps::PERSONAL_CAPABILITIES,
            None,
            None,
            false,
            false
        ),
        EscalationVerdict::Allow
    );
    crate::bot::registry::update_bot(&host, &sender.bot_id, |b| {
        b.capabilities = Some(Caps::NO_PERSONAL_CAPABILITIES)
    })
    .unwrap();
    let input = NewInput {
        context_records: Vec::new(),
        caller_run: None,
        from: InputSource::System,
        created_by: Some(goat2_contracts::Actor::Agent),
        sender_thread_id: Some(sender.session_thread_id),
        creation_source: Some(goat2_contracts::CreationSource::Mcp),
        kind: None,
        source: None,
        request_hash: None,
        target_boundary: None,
        text: "hello".into(),
        attachments: Vec::new(),
        mode: Some(InputMode::Followup),
        client_request_id: "capability-race".into(),
        model_override: None,
        quoted_message: None,
        trigger: None,
    };
    let admitted = ask(&host, &recipient.session_thread_id, |tx| {
        Msg::InputWithCeiling(input, recipient_card.engine.runtime_mode.clone(), tx)
    })
    .await;
    assert_eq!(
        admitted.unwrap_err().code,
        crate::api::Reason::CrossContextCapabilityDenied
    );
    host.shutdown().await;
}

#[tokio::test]
async fn thread_send_refuses_capability_change_before_admission() {
    use crate::api::WsHost;
    use goat2_contracts::bot::BotSessionCapabilities as Caps;
    use std::time::Duration;
    let (_dir, host, _, _) = make_host();
    let face = goat2_contracts::BotFace {
        shape: "circle".into(),
        color: "blue".into(),
        goat: false,
        image_url: None,
        image_crop: None,
    };
    let model = ModelSelection {
        instance_id: "codex".into(),
        model: "gpt-5".into(),
        options: None,
    };
    let sender = crate::bot::registry::create_bot(
        &host,
        "sender".into(),
        "test".into(),
        face.clone(),
        model.clone(),
        goat2_contracts::BotRole::Member,
    )
    .unwrap();
    let recipient = crate::bot::registry::create_bot(
        &host,
        "recipient".into(),
        "test".into(),
        face,
        model,
        goat2_contracts::BotRole::Main,
    )
    .unwrap();
    let run_id = RunId::new("real-send-race");
    host.runtime_update(&sender.session_thread_id, |rt| {
        rt.kind = Some(ThreadKind::Bot);
        rt.active_run = Some(run_id.clone());
        rt.process_generation = 1;
        rt.session_alive = true;
    });
    let caller = Caller {
        thread_id: sender.session_thread_id.clone(),
        run_id,
        process_generation: 1,
        kind: ThreadKind::Bot,
    };
    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel();
    super::super::commands::MEMORY_TEST_PAUSE
        .lock()
        .unwrap()
        .insert(
            format!("send-capability-pause:{}", caller.thread_id),
            super::super::commands::MergeTestPause {
                entered: entered_tx,
                release: release_rx,
            },
        );
    let sending_host = host.clone();
    let target = recipient.session_thread_id.clone();
    let send = tokio::spawn(async move {
        let args: ThreadSendArgs =
            serde_json::from_value(json!({"threadId": target, "text":"race message"})).unwrap();
        sending_host.mcp().thread_send(&caller, args).await
    });
    tokio::time::timeout(Duration::from_secs(10), entered_rx)
        .await
        .expect("send reached precheck")
        .unwrap();
    host.command(goat2_contracts::ClientFrame::UpdateBot {
        default_work_machine_id: None,
        fast_routing: None,
        cache_policy: None,
        runtime_mode: None,
        machine: None,
        capabilities: Some(Caps::NO_PERSONAL_CAPABILITIES),
        req_id: "race-update".into(),
        client_request_id: "race-update".into(),
        bot_id: sender.bot_id,
        name: None,
        purpose: None,
        face: None,
        default_model_selection: None,
        instructions: None,
        exclude_shared_memory: None,
        final_confirm: None,
        tools: None,
        connectors: None,
        approved_fallbacks: None,
        expected_pool_owner: None,
    })
    .await
    .unwrap();
    release_tx.send(()).unwrap();
    let result = tokio::time::timeout(Duration::from_secs(10), send)
        .await
        .expect("send finished")
        .unwrap();
    // Narrowing the sender bot stops its running work (bot::tools::stop_for_capabilities), so
    // the paused send meets a stopped run before its capability recheck; the admission-time
    // recheck itself is covered by the test above.
    assert_eq!(
        result.error().map(|e| e.reason.as_str()),
        Some("no_active_run")
    );
    assert!(host.store().read_after(&recipient.session_thread_id, 0).unwrap().iter().all(|line| !matches!(&line.event, LogEvent::InputAccepted(input) if input.text == "race message")));
    host.shutdown().await;
}

#[tokio::test]
async fn vault_access_serializes_with_capability_revocation() {
    use crate::api::WsHost;
    use goat2_contracts::bot::BotSessionCapabilities as Caps;
    use std::time::Duration;
    let (_dir, host, _, _) = make_host();
    let bot = crate::bot::registry::create_bot(
        &host,
        "vault".into(),
        "test".into(),
        goat2_contracts::BotFace {
            shape: "circle".into(),
            color: "blue".into(),
            goat: false,
            image_url: None,
            image_crop: None,
        },
        ModelSelection {
            instance_id: "codex".into(),
            model: "gpt-5".into(),
            options: None,
        },
        goat2_contracts::BotRole::Member,
    )
    .unwrap();
    let crate::screen::supervisor::VaultAccess::Granted(permit) =
        crate::bot::capabilities::try_vault_access(&host, &bot.session_thread_id)
    else {
        panic!("vault initially allowed");
    };
    let mut caps = Caps::PERSONAL_CAPABILITIES;
    caps.personal_vaults = false;
    assert!(
        tokio::time::timeout(
            Duration::from_millis(100),
            host.secrets_state().memory().send_fence_pause()
        )
        .await
        .is_err(),
        "a vault operation did not hold the policy fence"
    );
    drop(permit);
    let policy_update = host
        .secrets_state()
        .memory()
        .send_fence_pause()
        .await
        .unwrap();
    assert!(matches!(
        crate::bot::capabilities::try_vault_access(&host, &bot.session_thread_id),
        crate::screen::supervisor::VaultAccess::Busy
    ));
    drop(policy_update);
    host.command(goat2_contracts::ClientFrame::UpdateBot {
        default_work_machine_id: None,
        fast_routing: None,
        cache_policy: None,
        runtime_mode: None,
        machine: None,
        capabilities: Some(caps),
        req_id: "vault-revoke".into(),
        client_request_id: "vault-revoke".into(),
        bot_id: bot.bot_id,
        name: None,
        purpose: None,
        face: None,
        default_model_selection: None,
        instructions: None,
        exclude_shared_memory: None,
        final_confirm: None,
        tools: None,
        connectors: None,
        approved_fallbacks: None,
        expected_pool_owner: None,
    })
    .await
    .unwrap();
    assert!(matches!(
        crate::bot::capabilities::try_vault_access(&host, &bot.session_thread_id),
        crate::screen::supervisor::VaultAccess::Denied
    ));
    let caller = Caller {
        thread_id: bot.session_thread_id.clone(),
        run_id: RunId::new("vault-run"),
        process_generation: 1,
        kind: ThreadKind::Bot,
    };
    let result = host
        .finish_secret_handoff(
            &caller,
            &goat2_contracts::RequestId::new("saved-secret"),
            Some(goat2_contracts::SecretDelivery::File),
            &goat2_contracts::RequestOutcome::Saved,
        )
        .await;
    assert_eq!(
        result.error().map(|error| error.reason.as_str()),
        Some("capability_denied")
    );
    host.shutdown().await;
}

#[tokio::test]
async fn child_inherits_the_parent_capability_ceiling() {
    let (dir, host, _, _) = make_host();
    let bot = crate::bot::registry::create_bot(
        &host,
        "isolated".into(),
        "test".into(),
        goat2_contracts::BotFace {
            shape: "circle".into(),
            color: "blue".into(),
            goat: false,
            image_url: None,
            image_crop: None,
        },
        ModelSelection {
            instance_id: "codex".into(),
            model: "gpt-5".into(),
            options: None,
        },
        goat2_contracts::BotRole::Member,
    )
    .unwrap();
    crate::bot::registry::update_bot(&host, &bot.bot_id, |b| {
        b.capabilities =
            Some(goat2_contracts::bot::BotSessionCapabilities::NO_PERSONAL_CAPABILITIES)
    })
    .unwrap();
    let child = make_child(&host, &dir, &bot.session_thread_id, "child", None);
    let grandchild = make_child(&host, &dir, &child, "grandchild", None);
    assert_eq!(
        crate::bot::capabilities::effective_thread_capabilities(&host, &child),
        goat2_contracts::bot::BotSessionCapabilities::NO_PERSONAL_CAPABILITIES
    );
    assert_eq!(
        crate::bot::capabilities::effective_thread_capabilities(&host, &grandchild),
        goat2_contracts::bot::BotSessionCapabilities::NO_PERSONAL_CAPABILITIES
    );
    crate::bot::registry::update_bot(&host, &bot.bot_id, |b| {
        b.capabilities = Some(goat2_contracts::bot::BotSessionCapabilities::PERSONAL_CAPABILITIES)
    })
    .unwrap();
    assert_eq!(
        crate::bot::capabilities::effective_thread_capabilities(&host, &bot.session_thread_id),
        goat2_contracts::bot::BotSessionCapabilities::PERSONAL_CAPABILITIES,
        "the parent really did widen"
    );
    assert_eq!(
        crate::bot::capabilities::effective_thread_capabilities(&host, &child),
        goat2_contracts::bot::BotSessionCapabilities::NO_PERSONAL_CAPABILITIES,
        "a child keeps its spawn ceiling when its parent is widened"
    );
    host.shutdown().await;
    drop(host);
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let reopened = Host::open(
        HostOptions::new(
            dir.path().to_path_buf(),
            1,
            "ui-token".into(),
            dir.path().display().to_string(),
        ),
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    reopened.set_mcp_url("http://127.0.0.1:1/mcp".into());
    reopened.start(&[]).await.unwrap();
    assert_eq!(
        crate::bot::capabilities::effective_thread_capabilities(&reopened, &child),
        goat2_contracts::bot::BotSessionCapabilities::NO_PERSONAL_CAPABILITIES,
        "the captured ceiling survives a host restart"
    );
    reopened.shutdown().await;
}

#[tokio::test]
async fn explicit_and_legacy_memory_isolation_have_the_same_scope() {
    use goat2_contracts::bot::BotSessionCapabilities as Caps;
    let (_dir, host, _, _) = make_host();
    let bot = crate::bot::registry::create_bot(
        &host,
        "legacy".into(),
        "test".into(),
        goat2_contracts::BotFace {
            shape: "circle".into(),
            color: "blue".into(),
            goat: false,
            image_url: None,
            image_crop: None,
        },
        ModelSelection {
            instance_id: "codex".into(),
            model: "gpt-5".into(),
            options: None,
        },
        goat2_contracts::BotRole::Member,
    )
    .unwrap();
    crate::bot::registry::update_bot(&host, &bot.bot_id, |b| b.exclude_shared_memory = true)
        .unwrap();
    assert!(
        !crate::bot::capabilities::effective_thread_capabilities(&host, &bot.session_thread_id)
            .personal_memory
    );
    let caller = Caller {
        thread_id: bot.session_thread_id.clone(),
        run_id: RunId::new("scope"),
        process_generation: 1,
        kind: ThreadKind::Bot,
    };
    let legacy_scope = super::caller_bot_memory_scope(&host, &caller);
    assert!(legacy_scope.exclude_shared_memory);
    let own = format!("bots/{}/MEMORY.md", bot.bot_id);
    let own_path = host.secrets_state().memory().memory_root().join(&own);
    std::fs::create_dir_all(own_path.parent().unwrap()).unwrap();
    std::fs::write(&own_path, "- BOT_LOCAL_SCOPE_TEST\n").unwrap();
    assert!(
        crate::memory::access::authorize_bot_path(&caller.thread_id, &legacy_scope, &own).is_ok()
    );
    assert!(
        crate::memory::access::authorize_bot_path(&caller.thread_id, &legacy_scope, "USER.md")
            .is_err()
    );
    let legacy_read = host
        .mcp()
        .memory_read(
            &caller,
            crate::api::MemoryReadArgs {
                path: own.clone(),
                include_history: None,
            },
        )
        .await;
    assert!(
        legacy_read.is_ok(),
        "legacy bot-local memory should be readable: {legacy_read:?}"
    );
    let edit = |path: String, content: &str| crate::api::MemoryEditArgs {
        path,
        content: content.into(),
        base_revision: None,
        allow_shrink: None,
        source_id: None,
        client_request_id: None,
    };
    let legacy_write = host
        .mcp()
        .memory_edit(&caller, edit(own.clone(), "- legacy bot-local note\n"))
        .await;
    assert!(
        legacy_write.is_ok(),
        "legacy bot-local memory should be writable: {legacy_write:?}"
    );
    let caps = Caps {
        personal_memory: false,
        ..Caps::PERSONAL_CAPABILITIES
    };
    crate::bot::registry::update_bot(&host, &bot.bot_id, |b| {
        b.exclude_shared_memory = false;
        b.capabilities = Some(caps);
    })
    .unwrap();
    let explicit_scope = super::caller_bot_memory_scope(&host, &caller);
    assert_eq!(legacy_scope, explicit_scope);
    assert!(
        crate::memory::access::authorize_bot_path(&caller.thread_id, &explicit_scope, &own).is_ok()
    );
    assert!(
        crate::memory::access::authorize_bot_path(&caller.thread_id, &explicit_scope, "USER.md")
            .is_err()
    );
    let explicit_read = host
        .mcp()
        .memory_read(
            &caller,
            crate::api::MemoryReadArgs {
                path: own.clone(),
                include_history: None,
            },
        )
        .await;
    assert!(
        explicit_read.is_ok(),
        "explicit isolation should preserve bot-local memory: {explicit_read:?}"
    );
    let explicit_write = host
        .mcp()
        .memory_edit(&caller, edit(own, "- explicit bot-local note\n"))
        .await;
    assert!(
        explicit_write.is_ok(),
        "explicit isolation should permit bot-local writes: {explicit_write:?}"
    );
    let shared_write = host
        .mcp()
        .memory_edit(&caller, edit("USER.md".into(), "- forbidden shared note\n"))
        .await;
    assert_eq!(
        shared_write.error().map(|e| e.reason.as_str()),
        Some("capability_denied")
    );
    host.shutdown().await;
}

#[tokio::test]
async fn escalation_digest_binds_run_recipient_and_message() {
    use crate::bot::capabilities::{EscalationVerdict, evaluate_message_escalation};
    use goat2_contracts::bot::{BotSessionCapabilities as Caps, BotToolAllowlist, BotTools};
    let (dir, host, parent, caller) = make_host();
    let child = make_child(&host, &dir, &parent, "child", None);
    let sender = host.store().card(&parent).unwrap();
    let mut recipient = host.store().card(&child).unwrap();
    recipient.engine.runtime_mode = RuntimeMode::FullAccess;
    register_bot_fixture(&host, &parent);
    let mut bot = host.bots_snapshot().remove(0);
    bot.tools = Some(BotTools {
        mcp_servers: BotToolAllowlist::Only(vec![]),
        skills: BotToolAllowlist::Only(vec![]),
    });
    // The default access is Off: no external server at all.
    bot.connectors = Some(goat2_contracts::BotConnectorBindings::default());
    let evaluate = |message: &str| {
        evaluate_message_escalation(
            &sender,
            &recipient,
            &caller.run_id,
            message,
            Caps::NO_PERSONAL_CAPABILITIES,
            Caps::PERSONAL_CAPABILITIES,
            Some(&bot),
            None,
            false,
            true,
        )
    };
    let EscalationVerdict::NeedsHumanApproval(first) = evaluate("hello") else {
        panic!("expected approval")
    };
    let EscalationVerdict::NeedsHumanApproval(repeat) = evaluate("hello") else {
        panic!("expected approval")
    };
    let EscalationVerdict::NeedsHumanApproval(changed) = evaluate("changed") else {
        panic!("expected approval")
    };
    assert_eq!(first.approval_digest, repeat.approval_digest);
    assert_ne!(first.approval_digest, changed.approval_digest);
    assert_eq!(first.approval_digest.len(), 64);
    assert!(first.escalated_axes.contains(&"runtimeMode".to_owned()));
    assert!(first.escalated_axes.contains(&"personalMemory".to_owned()));
    assert!(first.escalated_axes.contains(&"tools".to_owned()));
    assert!(first.escalated_axes.contains(&"connectors".to_owned()));
    // Limits on external servers alone are enough, and a sender without limits exceeds nothing.
    let verdict = |sender_bot| {
        evaluate_message_escalation(
            &sender,
            &sender,
            &caller.run_id,
            "hello",
            Caps::PERSONAL_CAPABILITIES,
            Caps::PERSONAL_CAPABILITIES,
            sender_bot,
            None,
            false,
            false,
        )
    };
    bot.tools = None;
    assert!(matches!(
        verdict(Some(&bot)),
        EscalationVerdict::HardBlock { .. }
    ));
    let mut unlimited = bot.clone();
    unlimited.connectors = None;
    assert_eq!(verdict(Some(&unlimited)), EscalationVerdict::Allow);
    host.shutdown().await;
}

#[tokio::test]
async fn plan_worker_can_only_send_to_direct_parent() {
    let (dir, host, parent, _) =
        make_host_with_plan(tempfile::tempdir().unwrap(), Default::default(), true);
    let worker = create_thread(
        &host,
        None,
        NewThread {
            project_id: None,
            kind: ThreadKind::Worker,
            side_chat_of: None,
            title: "plan worker".into(),
            bot_id: None,
            parent: Some(ParentRef {
                thread_id: parent.clone(),
                by_item_id: ItemId::new("plan-item"),
                wake_policy: Default::default(),
            }),
            launched_by: None,
            engine: EngineConfig {
                additional_workspace_roots: None,
                interaction_mode: Some(goat2_contracts::ProviderInteractionMode::Plan),
                provider_instance_id: "codex".into(),
                model_selection: ModelSelection {
                    instance_id: "codex".into(),
                    model: "gpt-5".into(),
                    options: None,
                },
                runtime_mode: RuntimeMode::Auto,
                cwd: dir.path().display().to_string(),
            },
            bot_work_kind: None,
        },
    )
    .unwrap()
    .id;
    let sibling = make_child(&host, &dir, &parent, "sibling", None);
    let run_id = RunId::new("plan-worker-run");
    host.runtime_update(&worker, |rt| {
        rt.kind = Some(ThreadKind::Worker);
        rt.active_run = Some(run_id.clone());
        rt.process_generation = 1;
        rt.session_alive = true;
    });
    let caller = Caller {
        thread_id: worker,
        run_id,
        process_generation: 1,
        kind: ThreadKind::Worker,
    };
    let send = |id: &ThreadId| {
        serde_json::from_value::<ThreadSendArgs>(json!({"threadId":id,"text":"hello"})).unwrap()
    };
    let rejected = host.mcp().thread_send(&caller, send(&sibling)).await;
    assert_eq!(
        rejected.error().map(|e| e.reason.as_str()),
        Some("read_only_worker_parent_only")
    );
    let parent_result = host.mcp().thread_send(&caller, send(&parent)).await;
    assert!(
        parent_result.is_ok(),
        "parent send failed: {parent_result:?}"
    );
    host.shutdown().await;
}

#[tokio::test]
async fn thread_list_returns_both_threads_and_children_includes_launched_and_filters() {
    let (dir, host, parent_id, caller) = make_host();
    let child_id = make_child(&host, &dir, &parent_id, "Subagent Alpha", None);
    let alpha_peer = make_top_level(
        &host,
        &dir,
        "Checkout Bug Investigation",
        Some(ProjectId::new("proj-alpha")),
    );
    let beta_peer = make_top_level(
        &host,
        &dir,
        "Billing Cleanup",
        Some(ProjectId::new("proj-beta")),
    );

    // Launch a local top-level thread via thread.launch so it shows up in default thread.list.
    let launched_res = host
        .mcp()
        .thread_launch(
            &caller,
            ThreadLaunchArgs {
                parent_thread_id: None,
                job_id: None,
                job_key: None,
                session_key: None,
                job_title: None,
                agent: None,
                capabilities: None,
                interaction_mode: None,
                title: "Launched Local Thread".into(),
                host: None,
                project_id: None,
                cwd: Some(dir.path().display().to_string()),
                scratch: None,
                generate_title: None,
                model_selection: None,
                runtime_mode: None,
                workspace_strategy: None,
                message: None,
                notify_on_completion: None,
                linked: None,
                report_delivery: None,
                client_request_id: Some("launch-local-1".into()),
                bot_work_kind: None,
                attachments: None,
            },
        )
        .await;
    let SurfaceResult::Ok {
        value: launched, ..
    } = launched_res
    else {
        panic!("thread_launch failed: {launched_res:?}");
    };
    let launched_id = launched["threadId"].as_str().unwrap().to_owned();

    // Default child-listing mode includes direct children AND locally launched threads, and returns both `children` and `threads`.
    let SurfaceResult::Ok {
        value: default_list,
        ..
    } = host
        .mcp()
        .thread_list(&caller, ThreadListArgs::default())
        .await
    else {
        panic!("default thread_list failed");
    };
    assert_eq!(default_list["children"], default_list["threads"]);
    let default_ids: BTreeSet<String> = default_list["threads"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["threadId"].as_str().unwrap().to_owned())
        .collect();
    assert!(default_ids.contains(child_id.as_str()), "{default_ids:?}");
    assert!(default_ids.contains(&launched_id), "{default_ids:?}");
    assert!(!default_ids.contains(alpha_peer.as_str()));

    // Project-scoped filter with projectId excludes workers by default.
    let SurfaceResult::Ok {
        value: beta_list, ..
    } = host
        .mcp()
        .thread_list(
            &caller,
            serde_json::from_value(json!({ "projectId": "proj-beta" })).unwrap(),
        )
        .await
    else {
        panic!("projectId thread_list failed");
    };
    let beta_ids: Vec<&str> = beta_list["threads"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["threadId"].as_str().unwrap())
        .collect();
    assert_eq!(beta_ids, vec![beta_peer.as_str()]);

    // allProjects + titleContains matches across projects case-insensitively.
    let SurfaceResult::Ok {
        value: search_list, ..
    } = host
        .mcp()
        .thread_list(
            &caller,
            serde_json::from_value(json!({
                "allProjects": true,
                "titleContains": "checkout"
            }))
            .unwrap(),
        )
        .await
    else {
        panic!("allProjects + titleContains thread_list failed");
    };
    let found_ids: Vec<&str> = search_list["threads"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["threadId"].as_str().unwrap())
        .collect();
    assert_eq!(found_ids, vec![alpha_peer.as_str()]);

    host.shutdown().await;
}

#[tokio::test]
async fn thread_read_supports_before_position_alias_tail_and_own_thread() {
    let (_dir, host, parent_id, caller) = make_host();
    for n in 1..=4 {
        host.append(
            &parent_id,
            vec![LogEvent::UserNotified(UserNotified {
                work: None,
                stall: None,
                webhook: None,
                run_id: Some(caller.run_id.clone()),
                kind: NotifyKind::Ack,
                text: format!("note-{n}"),
                source: None,
            })],
        )
        .unwrap();
    }

    // Read own thread using `tail`.
    let args: ThreadReadArgs = serde_json::from_value(json!({
        "threadId": parent_id,
        "tail": 2
    }))
    .unwrap();
    let SurfaceResult::Ok { value: page1, .. } = host.mcp().thread_read(&caller, args).await else {
        panic!("own thread_read failed");
    };
    assert_eq!(page1["card"]["threadId"], parent_id.as_str());
    assert_eq!(page1["thread"], page1["card"]);
    let lines1 = page1["lines"].as_array().unwrap();
    assert_eq!(lines1.len(), 2);
    let first_seq = lines1[0]["seq"].as_u64().unwrap();

    // Read earlier page using GOAT 1 `beforePosition` alias.
    let args2: ThreadReadArgs = serde_json::from_value(json!({
        "threadId": parent_id,
        "beforePosition": first_seq,
        "limit": 2
    }))
    .unwrap();
    assert_eq!(args2.before, Some(first_seq));
    let SurfaceResult::Ok { value: page2, .. } = host.mcp().thread_read(&caller, args2).await
    else {
        panic!("beforePosition thread_read failed");
    };
    let lines2 = page2["lines"].as_array().unwrap();
    assert!(!lines2.is_empty());
    assert!(
        lines2
            .iter()
            .all(|l| l["seq"].as_u64().unwrap() < first_seq)
    );

    host.shutdown().await;
}

#[tokio::test]
async fn decision_request_creates_durable_decision_with_valid_profile_and_clean_return() {
    let (_dir, host, parent_id, caller) = make_host();
    let args = DecisionRequestArgs {
        title: "Ship release candidate?".into(),
        context: "All integration checks passed except one flaky timeout.".into(),
        options: vec![
            DecisionOption {
                id: "ship".into(),
                label: "Ship now".into(),
                consequence: "Cuts RC immediately.".into(),
            },
            DecisionOption {
                id: "hold".into(),
                label: "Hold".into(),
                consequence: String::new(),
            },
        ],
        recommended: Some("ship".into()),
        required_profile: Some("owner".into()),
        expires_at: None,
        client_request_id: Some("dec-rc-1".into()),
    };

    // Unknown requiredProfile must be rejected before creating any request.
    let mut bad_profile = args.clone();
    bad_profile.required_profile = Some("unknown-profile".into());
    bad_profile.client_request_id = Some("dec-rc-bad-profile".into());
    let SurfaceResult::Error { error } = host.mcp().decision_request(&caller, bad_profile).await
    else {
        panic!("invalid requiredProfile must fail");
    };
    assert_eq!(error.code, ErrorCode::InvalidRequest);
    assert_eq!(error.reason, "invalid_params");

    // Blank requiredProfile must also be rejected.
    let mut blank_profile = args.clone();
    blank_profile.required_profile = Some("   ".into());
    blank_profile.client_request_id = Some("dec-rc-blank-profile".into());
    let SurfaceResult::Error { error } = host.mcp().decision_request(&caller, blank_profile).await
    else {
        panic!("blank requiredProfile must fail");
    };
    assert_eq!(error.code, ErrorCode::InvalidRequest);

    let SurfaceResult::Ok { value, .. } = host.mcp().decision_request(&caller, args.clone()).await
    else {
        panic!("decision_request must return Ok with durable decision id and item");
    };
    let decision_id = value["id"].as_str().expect("decision id");
    let request_id = value["requestId"].as_str().expect("requestId");
    assert_eq!(decision_id, format!("decision:{parent_id}:{request_id}"));
    assert_eq!(value["status"], "open");
    assert_eq!(value["requiredProfile"], "owner");
    assert_eq!(value["item"]["id"], decision_id);

    // Returned decision id is directly readable through decision.read.
    let read_res = host
        .mcp()
        .decision_read(
            &caller,
            crate::bot::decisions::DecisionReadArgs {
                id: decision_id.to_owned(),
                host: None,
            },
        )
        .await;
    assert!(read_res.is_ok(), "decision.read failed: {read_res:?}");

    let fold = host.store().fold(&parent_id).unwrap();
    let open = fold
        .open_requests
        .iter()
        .find(|r| r.request_id.as_str() == request_id)
        .expect("durable decision request must be open in fold");
    assert_eq!(open.kind, RequestKind::Decision);
    assert!(open.context.as_deref().unwrap_or("").contains("owner"));

    // Omitting requiredProfile must omit the key from the response rather than fabricating one.
    let mut without_profile = args.clone();
    without_profile.required_profile = None;
    without_profile.client_request_id = Some("dec-rc-no-profile".into());
    let SurfaceResult::Ok {
        value: no_prof_val, ..
    } = host.mcp().decision_request(&caller, without_profile).await
    else {
        panic!("decision_request without requiredProfile must succeed");
    };
    assert!(
        no_prof_val.get("requiredProfile").is_none(),
        "omitted requiredProfile must not be fabricated in response: {no_prof_val}"
    );

    // Idempotent replay with same key + different payload must fail with idempotency_mismatch.
    let mut mismatched = args.clone();
    mismatched.title = "Different decision title".into();
    let SurfaceResult::Error { error } = host.mcp().decision_request(&caller, mismatched).await
    else {
        panic!("reusing clientRequestId with different payload must conflict");
    };
    assert_eq!(error.code, ErrorCode::Conflict);
    assert_eq!(error.reason, "idempotency_mismatch");

    // Unknown recommended option id must be rejected.
    let mut bad_rec = args.clone();
    bad_rec.client_request_id = Some("dec-rc-bad-rec".into());
    bad_rec.recommended = Some("does-not-exist".into());
    let SurfaceResult::Error { error } = host.mcp().decision_request(&caller, bad_rec).await else {
        panic!("invalid recommended option must fail");
    };
    assert_eq!(error.code, ErrorCode::InvalidRequest);

    // Retry with same clientRequestId returns the same decision idempotently.
    let SurfaceResult::Ok {
        value: retry_val, ..
    } = host.mcp().decision_request(&caller, args).await
    else {
        panic!("retry decision_request must return Ok");
    };
    assert_eq!(retry_val["id"], decision_id);
    assert_eq!(retry_val["requestId"], request_id);

    host.shutdown().await;
}

#[tokio::test]
async fn thread_read_honors_view_run_limit_and_max_chars_per_item() {
    let (_dir, host, parent_id, caller) = make_host();
    for (idx, run_name) in ["run_1", "run_2", "run_3"].into_iter().enumerate() {
        host.append(
            &parent_id,
            vec![LogEvent::UserNotified(UserNotified {
                work: None,
                stall: None,
                webhook: None,
                run_id: Some(RunId::new(run_name)),
                kind: NotifyKind::Ack,
                text: format!("message-{idx}-{}", "x".repeat(40)),
                source: None,
            })],
        )
        .unwrap();
    }

    // Invalid view is rejected rather than silently ignored.
    let bad_view: ThreadReadArgs = serde_json::from_value(json!({
        "threadId": parent_id,
        "view": "unknown_mode"
    }))
    .unwrap();
    let SurfaceResult::Error { error } = host.mcp().thread_read(&caller, bad_view).await else {
        panic!("invalid view must fail");
    };
    assert_eq!(error.code, ErrorCode::InvalidRequest);

    // Summary view omits timeline lines and includes summaryDigest.
    let summary_args: ThreadReadArgs = serde_json::from_value(json!({
        "threadId": parent_id,
        "view": "summary"
    }))
    .unwrap();
    let SurfaceResult::Ok {
        value: summary_val, ..
    } = host.mcp().thread_read(&caller, summary_args).await
    else {
        panic!("summary view failed");
    };
    assert_eq!(summary_val["view"], "summary");
    assert_eq!(summary_val["lines"].as_array().unwrap().len(), 0);
    assert!(summary_val["summaryDigest"].is_object());

    // runLimit restricts lines to newest N runs and maxCharsPerItem truncates item text.
    let filtered_args: ThreadReadArgs = serde_json::from_value(json!({
        "threadId": parent_id,
        "view": "messages",
        "runLimit": 1,
        "maxCharsPerItem": 12
    }))
    .unwrap();
    let SurfaceResult::Ok {
        value: filtered_val,
        ..
    } = host.mcp().thread_read(&caller, filtered_args).await
    else {
        panic!("filtered thread_read failed");
    };
    let lines = filtered_val["lines"].as_array().unwrap();
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0]["runId"], "run_3");
    assert!(lines[0]["text"].as_str().unwrap().chars().count() <= 12);
    assert_eq!(filtered_val["hasMore"], true);

    host.shutdown().await;
}

#[tokio::test]
async fn thread_wait_honors_run_id_and_until_delegated_work_settled() {
    let (dir, host, parent_id, caller) = make_host();
    let child_id = make_child(&host, &dir, &parent_id, "Wait Child", None);
    let run_done = RunId::new("run_child_done");
    host.append(
        &child_id,
        vec![
            LogEvent::RunStarted(goat2_contracts::RunStarted {
                run_id: run_done.clone(),
                input_ids: Vec::new(),
                generation: 1,
                engine_ref: None,
            }),
            LogEvent::RunFinished(goat2_contracts::RunFinished {
                run_id: run_done.clone(),
                outcome: goat2_contracts::RunOutcome::Completed,
                reason: None,
                stopped_by: None,
                token_usage: None,
                model_unavailable: None,
            }),
        ],
    )
    .unwrap();

    // Unknown explicit runId returns NotFound/run_not_found instead of idle.
    let SurfaceResult::Error { error } = host
        .mcp()
        .thread_wait(
            &caller,
            ThreadWaitArgs {
                thread_id: child_id.clone(),
                timeout_ms: Some(100),
                host: None,
                run_id: Some(RunId::new("run_missing")),
                until_delegated_work_settled: None,
                after_seq: None,
                input_id: None,
                return_reply: None,
            },
        )
        .await
    else {
        panic!("unknown runId must fail");
    };
    assert_eq!(error.code, ErrorCode::NotFound);
    assert_eq!(error.reason, "run_not_found");

    // Known finished runId returns completed immediately and honors untilDelegatedWorkSettled.
    let SurfaceResult::Ok { value, .. } = host
        .mcp()
        .thread_wait(
            &caller,
            ThreadWaitArgs {
                thread_id: child_id.clone(),
                timeout_ms: Some(100),
                host: None,
                run_id: Some(run_done.clone()),
                until_delegated_work_settled: Some(true),
                after_seq: None,
                input_id: None,
                return_reply: None,
            },
        )
        .await
    else {
        panic!("finished runId wait must succeed");
    };
    assert_eq!(value["released"], "completed");
    assert_eq!(value["runId"], run_done.as_str());
    assert_eq!(value["delegatedWorkSettled"], true);

    host.shutdown().await;
}

#[tokio::test]
async fn report_result_validates_and_preserves_metadata_and_run_id() {
    let (dir, host, parent_id, _caller) = make_host();
    let child_id = make_child(&host, &dir, &parent_id, "Worker Child", None);
    let worker_run = RunId::new("run_worker_1");
    host.runtime_update(&child_id, |rt| {
        rt.kind = Some(ThreadKind::Worker);
        rt.active_run = Some(worker_run.clone());
        rt.session_alive = true;
        rt.process_generation = 1;
    });
    let worker_caller = Caller {
        thread_id: child_id.clone(),
        run_id: worker_run.clone(),
        kind: ThreadKind::Worker,
        process_generation: 1,
    };

    // Mismatched runId is rejected.
    let SurfaceResult::Error { error } = host
        .mcp()
        .report_result(
            &worker_caller,
            ReportResultArgs {
                outcome: ReportOutcome::Succeeded,
                summary: "Done".into(),
                branch: None,
                commits: None,
                pull_requests: None,
                tests: None,
                run_id: Some(RunId::new("run_other")),
            },
        )
        .await
    else {
        panic!("mismatched runId must fail");
    };
    assert_eq!(error.code, ErrorCode::InvalidRequest);
    assert_eq!(error.reason, "invalid_run");

    // Invalid commit SHA is rejected.
    let SurfaceResult::Error { error } = host
        .mcp()
        .report_result(
            &worker_caller,
            ReportResultArgs {
                outcome: ReportOutcome::Succeeded,
                summary: "Done".into(),
                branch: None,
                commits: Some(vec!["not-hex!".into()]),
                pull_requests: None,
                tests: None,
                run_id: None,
            },
        )
        .await
    else {
        panic!("invalid commit must fail");
    };
    assert_eq!(error.code, ErrorCode::InvalidRequest);

    // Valid metadata is recorded into the worker's report summary and echoed.
    let SurfaceResult::Ok { value, .. } = host
        .mcp()
        .report_result(
            &worker_caller,
            ReportResultArgs {
                outcome: ReportOutcome::Succeeded,
                summary: "Implemented fixes.".into(),
                branch: Some("feat/mcp-fixes".into()),
                commits: Some(vec!["deadbeef".into()]),
                pull_requests: Some(vec!["https://github.com/acme/repo/pull/99".into()]),
                tests: Some(vec!["cargo test -p goat2-host".into()]),
                run_id: Some(worker_run.clone()),
            },
        )
        .await
    else {
        panic!("valid report_result must succeed");
    };
    assert_eq!(value["recorded"], true);
    assert_eq!(value["branch"], "feat/mcp-fixes");
    assert_eq!(value["commits"], json!(["deadbeef"]));
    let stored = host.runtime_of(&child_id).and_then(|rt| rt.report).unwrap();
    assert!(stored.1.contains("Branch: feat/mcp-fixes"));
    assert!(stored.1.contains("Commits: deadbeef"));
    assert!(stored.1.contains("https://github.com/acme/repo/pull/99"));
    assert!(stored.1.contains("cargo test -p goat2-host"));
    let lines = host.store().read_after(&child_id, 0).unwrap();
    let report = lines
        .iter()
        .find_map(|line| match &line.event {
            LogEvent::ThreadChanged(change) => change.report.as_ref().and_then(|r| r.as_ref()),
            _ => None,
        })
        .expect("successful report must be appended to the child log");
    assert_eq!(report.run_id, worker_run);
    assert_eq!(
        report.outcome,
        goat2_contracts::ThreadReportOutcome::Succeeded
    );
    assert_eq!(report.summary, stored.1);

    host.shutdown().await;
}

#[tokio::test]
async fn report_result_append_failure_is_not_acknowledged() {
    let (dir, host, parent_id, _caller) = make_host_with_faults(goat2_thread_store::Faults {
        fail_log_syncs: true,
        ..Default::default()
    });
    let child_id = make_child(&host, &dir, &parent_id, "Failed Report Child", None);
    let worker_run = RunId::new("run_worker_report_failure");
    host.runtime_update(&child_id, |rt| {
        rt.kind = Some(ThreadKind::Worker);
        rt.active_run = Some(worker_run.clone());
        rt.session_alive = true;
        rt.process_generation = 1;
    });
    let caller = Caller {
        thread_id: child_id.clone(),
        run_id: worker_run,
        kind: ThreadKind::Worker,
        process_generation: 1,
    };
    let result = host
        .mcp()
        .report_result(
            &caller,
            ReportResultArgs {
                outcome: ReportOutcome::Blocked,
                summary: "must not acknowledge".into(),
                branch: None,
                commits: None,
                pull_requests: None,
                tests: None,
                run_id: None,
            },
        )
        .await;
    assert!(matches!(result, SurfaceResult::Error { .. }), "{result:?}");
    assert!(
        host.runtime_of(&child_id)
            .and_then(|rt| rt.report)
            .is_none()
    );
    host.shutdown().await;
}

#[tokio::test]
async fn task_cancel_honors_reason_validation_and_client_request_id() {
    let (dir, host, parent_id, caller) = make_host();
    let child_id = make_child(&host, &dir, &parent_id, "Cancel Child", None);

    // Blank reason is rejected.
    let SurfaceResult::Error { error } = host
        .mcp()
        .task_cancel(
            &caller,
            TaskCancelArgs {
                task_id: child_id.clone(),
                reason: Some("   ".into()),
                client_request_id: Some("cancel-blank".into()),
                host: None,
            },
        )
        .await
    else {
        panic!("blank reason must fail");
    };
    assert_eq!(error.code, ErrorCode::InvalidRequest);

    // Valid cancel with clientRequestId replays identically and rejects mismatched args.
    let first = host
        .mcp()
        .task_cancel(
            &caller,
            TaskCancelArgs {
                task_id: child_id.clone(),
                reason: Some("Superseded".into()),
                client_request_id: Some("cancel-key-1".into()),
                host: None,
            },
        )
        .await;
    assert!(first.is_ok(), "{first:?}");
    let replay = host
        .mcp()
        .task_cancel(
            &caller,
            TaskCancelArgs {
                task_id: child_id.clone(),
                reason: Some("Superseded".into()),
                client_request_id: Some("cancel-key-1".into()),
                host: None,
            },
        )
        .await;
    assert_eq!(first, replay);

    let SurfaceResult::Error { error } = host
        .mcp()
        .task_cancel(
            &caller,
            TaskCancelArgs {
                task_id: child_id.clone(),
                reason: Some("Different reason".into()),
                client_request_id: Some("cancel-key-1".into()),
                host: None,
            },
        )
        .await
    else {
        panic!("mismatched clientRequestId on task_cancel must conflict");
    };
    assert_eq!(error.code, ErrorCode::Conflict);
    assert_eq!(error.reason, "idempotency_mismatch");

    host.shutdown().await;
}

#[tokio::test]
async fn task_create_exposes_child_task_identity() {
    let (_dir, host, _parent_id, caller) = make_host();
    let args: crate::api::TaskCreateArgs = serde_json::from_value(json!({
            "task": "Inspect the bounded task", "title": "Task identity", "clientRequestId": "task-shape"
        })).unwrap();
    let SurfaceResult::Ok { value, .. } = host.mcp().task_create(&caller, args).await else {
        panic!("task.create failed")
    };
    let task_id = value["taskId"].as_str().expect("taskId");
    assert_eq!(value["childThreadId"], task_id);
    assert_eq!(value["started"]["childThreadId"], task_id);
    assert_eq!(value["link"], value["started"]["link"]);
    assert!(matches!(
        host.mcp()
            .task_read(
                &caller,
                TaskReadArgs {
                    task_id: ThreadId::new(task_id),
                    host: None
                }
            )
            .await,
        SurfaceResult::Ok { .. }
    ));
    host.shutdown().await;
}

#[tokio::test]
async fn task_read_and_task_cancel_operate_on_child_task() {
    let (dir, host, parent_id, caller) = make_host();
    let child_id = make_child(&host, &dir, &parent_id, "Bounded Task", None);
    host.runtime_update(&child_id, |rt| {
        rt.report = Some((ReportOutcome::Succeeded, "All checks green".into()));
    });

    let SurfaceResult::Ok {
        value: read_val, ..
    } = host
        .mcp()
        .task_read(
            &caller,
            TaskReadArgs {
                task_id: child_id.clone(),
                host: None,
            },
        )
        .await
    else {
        panic!("task_read failed");
    };
    assert_eq!(read_val["taskId"], child_id.as_str());
    assert_eq!(read_val["threadId"], child_id.as_str());
    assert_eq!(read_val["card"]["threadId"], child_id.as_str());
    assert_eq!(read_val["result"]["outcome"], "succeeded");
    assert_eq!(read_val["result"]["summary"], "All checks green");

    let SurfaceResult::Ok {
        value: cancel_val, ..
    } = host
        .mcp()
        .task_cancel(
            &caller,
            TaskCancelArgs {
                task_id: child_id.clone(),
                reason: Some("No longer needed".into()),
                client_request_id: Some("cancel-1".into()),
                host: None,
            },
        )
        .await
    else {
        panic!("task_cancel failed");
    };
    assert_eq!(cancel_val["taskId"], child_id.as_str());
    assert_eq!(cancel_val["cancelled"], false);
    assert_eq!(cancel_val["status"], "not_running");
    assert_eq!(cancel_val["reason"], "No longer needed");

    host.shutdown().await;
}

#[tokio::test]
async fn task_cancel_cancels_slot_waiting_task_and_prevents_it_from_starting() {
    use crate::api::WsHost;
    use std::time::Duration;

    let dir = tempfile::tempdir().unwrap();
    let store: Arc<dyn ThreadStore> = Arc::new(LaneAStore::open(dir.path()).unwrap().0);
    let mut opts = HostOptions::new(
        dir.path().to_path_buf(),
        1,
        "ui-token".into(),
        dir.path().display().to_string(),
    );
    opts.max_runs = Some(1);
    let fake = Arc::new(FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    }));
    let stall = StallRecorder::open(dir.path()).unwrap();
    let host = Host::open(opts, store, fake.clone(), stall).unwrap();
    host.start(&[]).await.unwrap();

    let parent = create_thread(
        &host,
        None,
        NewThread {
            project_id: Some(ProjectId::new("proj-alpha")),
            kind: ThreadKind::User,
            side_chat_of: None,
            title: "Parent".into(),
            bot_id: None,
            parent: None,
            launched_by: None,
            engine: EngineConfig {
                additional_workspace_roots: None,
                interaction_mode: None,
                provider_instance_id: "codex".into(),
                model_selection: ModelSelection {
                    instance_id: "codex".into(),
                    model: "gpt-5.3-codex".into(),
                    options: None,
                },
                runtime_mode: RuntimeMode::Auto,
                cwd: dir.path().display().to_string(),
            },
            bot_work_kind: None,
        },
    )
    .unwrap();
    let parent_run = RunId::new("run_parent_slot_test");
    host.runtime_update(&parent.id, |rt| {
        rt.kind = Some(ThreadKind::User);
        rt.active_run = Some(parent_run.clone());
        rt.session_alive = true;
        rt.process_generation = 1;
    });
    let caller = Caller {
        process_generation: 1,
        thread_id: parent.id.clone(),
        run_id: parent_run,
        kind: ThreadKind::User,
    };

    // Occupy the single concurrency slot with child A.
    let child_a = make_child(&host, &dir, &parent.id, "Slot Holder", None);
    let child_b = make_child(&host, &dir, &parent.id, "Queued Before Slot", None);

    host.command(goat2_contracts::ClientFrame::SendInput {
        machine: None,
        context_records: None,
        req_id: "r-a".into(),
        client_request_id: "in-slot-a".into(),
        thread_id: child_a.clone(),
        text: "hold the only run slot".into(),
        mode: goat2_contracts::InputMode::Followup,
        attachments: None,
        workspace_strategy: None,
        expected_pool_owner: None,
        model_override: None,
        quoted_message: None,
    })
    .await
    .unwrap();
    let start = std::time::Instant::now();
    while fake.active_turn(&child_a).is_none() {
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "child A did not start"
        );
        // discipline-allow: test-fixed-sleep moved unchanged from core/mcp_ops.rs
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    // Start child B while the single run slot is busy -> child B waits in WaitingPermit.
    host.command(goat2_contracts::ClientFrame::SendInput {
        machine: None,
        context_records: None,
        req_id: "r-b".into(),
        client_request_id: "in-slot-b".into(),
        thread_id: child_b.clone(),
        text: "must be cancelled before getting a slot".into(),
        mode: goat2_contracts::InputMode::Followup,
        attachments: None,
        workspace_strategy: None,
        expected_pool_owner: None,
        model_override: None,
        quoted_message: None,
    })
    .await
    .unwrap();
    let wait_start = std::time::Instant::now();
    while !host.runtime_of(&child_b).is_some_and(|rt| rt.busy) {
        assert!(
            wait_start.elapsed() < Duration::from_secs(5),
            "child B did not enter waiting state"
        );
        // discipline-allow: test-fixed-sleep moved unchanged from core/mcp_ops.rs
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(fake.active_turn(&child_b).is_none());

    // Cancel child B before it gets a slot.
    let SurfaceResult::Ok {
        value: cancel_val, ..
    } = host
        .mcp()
        .task_cancel(
            &caller,
            TaskCancelArgs {
                task_id: child_b.clone(),
                reason: Some("Slot no longer needed".into()),
                client_request_id: Some("cancel-slot-wait-b".into()),
                host: None,
            },
        )
        .await
    else {
        panic!("task_cancel on slot-waiting child must succeed");
    };
    assert_eq!(cancel_val["cancelled"], true);
    assert_eq!(cancel_val["status"], "cancelled_before_start");
    assert!(cancel_val["stoppedRunId"].is_null());

    // Release child A's slot and verify child B NEVER starts.
    assert!(fake.finish_turn(&child_a, "done"));
    let done_start = std::time::Instant::now();
    while host.runtime_of(&child_a).is_some_and(|rt| rt.busy) {
        assert!(
            done_start.elapsed() < Duration::from_secs(5),
            "child A did not finish"
        );
        // discipline-allow: test-fixed-sleep moved unchanged from core/mcp_ops.rs
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    // discipline-allow: test-fixed-sleep moved unchanged from core/mcp_ops.rs
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(
        fake.turn_texts(&child_b).is_empty(),
        "cancelled slot-waiting child B must never start after slot frees"
    );
    assert_eq!(
        host.store().card(&child_b).unwrap().status,
        goat2_contracts::ThreadStatus::Queued,
        "cancelled slot-waiting child B stays held as Queued rather than Running"
    );
    assert!(
        host.is_queue_held(&child_b),
        "cancelled slot-waiting child B queue must stay held"
    );
    assert!(
        host.runtime_of(&child_b)
            .and_then(|rt| rt.active_run)
            .is_none(),
        "cancelled child B must have no active run"
    );

    host.shutdown().await;
}

#[tokio::test]
async fn thread_search_returns_matching_threads_and_rejects_blank_query() {
    let (dir, host, _parent_id, caller) = make_host();
    let match_id = make_top_level(
        &host,
        &dir,
        "Deploy Kubernetes cluster",
        Some(ProjectId::new("proj-infra")),
    );
    let _other_id = make_top_level(
        &host,
        &dir,
        "Refactor CSS layout",
        Some(ProjectId::new("proj-web")),
    );

    let SurfaceResult::Error { error } = host
        .mcp()
        .thread_search(
            &caller,
            ThreadSearchArgs {
                query: "   ".into(),
                ..Default::default()
            },
        )
        .await
    else {
        panic!("blank query should fail");
    };
    assert_eq!(error.code, ErrorCode::InvalidRequest);

    // Default search stays scoped to caller's project (parent has proj-alpha, not proj-infra).
    let SurfaceResult::Ok {
        value: scoped_default,
        ..
    } = host
        .mcp()
        .thread_search(
            &caller,
            ThreadSearchArgs {
                query: "kubernetes".into(),
                limit: Some(10),
                ..Default::default()
            },
        )
        .await
    else {
        panic!("default scoped thread_search failed");
    };
    assert_eq!(scoped_default["total"], 0);

    // Explicit allProjects: true searches across all projects.
    let SurfaceResult::Ok {
        value: all_proj_res,
        ..
    } = host
        .mcp()
        .thread_search(
            &caller,
            ThreadSearchArgs {
                query: "kubernetes".into(),
                all_projects: Some(true),
                limit: Some(10),
                ..Default::default()
            },
        )
        .await
    else {
        panic!("allProjects thread_search failed");
    };
    assert_eq!(all_proj_res["total"], 1);

    let SurfaceResult::Ok { value, .. } = host
        .mcp()
        .thread_search(
            &caller,
            ThreadSearchArgs {
                query: "kubernetes".into(),
                project_id: Some(ProjectId::new("proj-infra")),
                limit: Some(10),
                ..Default::default()
            },
        )
        .await
    else {
        panic!("thread_search failed");
    };
    assert_eq!(value["total"], 1);
    assert_eq!(value["hits"][0]["threadId"], match_id.as_str());
    assert_eq!(value["threads"][0]["threadId"], match_id.as_str());

    host.shutdown().await;
}

#[tokio::test]
async fn mcp_host_diagnostics_rejects_out_of_range_args_without_silent_clamp() {
    let (_dir, host, _parent_id, caller) = make_host();

    for invalid_limit in [
        0usize,
        crate::diagnostics::DEFAULT_RING_CAPACITY + 1,
        10_000,
    ] {
        let SurfaceResult::Error { error } = host
            .mcp()
            .mcp_host_diagnostics(
                &caller,
                crate::api::HostDiagnosticsArgs {
                    log_limit: Some(invalid_limit),
                    ..Default::default()
                },
            )
            .await
        else {
            panic!("logLimit={invalid_limit} must be rejected instead of silently clamped");
        };
        assert_eq!(error.code, ErrorCode::InvalidRequest);
        assert_eq!(error.reason, "invalid_params");
    }

    let SurfaceResult::Error { error } = host
        .mcp()
        .mcp_host_diagnostics(
            &caller,
            crate::api::HostDiagnosticsArgs {
                log_category: Some("   ".to_owned()),
                ..Default::default()
            },
        )
        .await
    else {
        panic!("blank logCategory must be rejected");
    };
    assert_eq!(error.code, ErrorCode::InvalidRequest);
    assert_eq!(error.reason, "invalid_params");

    // Boundary values 1 and DEFAULT_RING_CAPACITY remain accepted.
    for valid_limit in [1usize, crate::diagnostics::DEFAULT_RING_CAPACITY] {
        let res = host
            .mcp()
            .mcp_host_diagnostics(
                &caller,
                crate::api::HostDiagnosticsArgs {
                    log_limit: Some(valid_limit),
                    ..Default::default()
                },
            )
            .await;
        assert!(
            matches!(res, SurfaceResult::Ok { .. }),
            "logLimit={valid_limit} should succeed, got {res:?}"
        );
    }

    host.shutdown().await;
}

#[test]
fn core_extra_catalog_entries_parse_and_match_struct_schemas() {
    let entries: Vec<serde_json::Value> = serde_json::from_str(
        goat2_host_mcp_catalog::SOURCES
            .iter()
            .find(|s| s.name == "catalog/core_extra.json")
            .expect("core_extra.json source")
            .json,
    )
    .expect("core_extra.json must be valid JSON array");
    assert_eq!(entries.len(), 7);

    fn check_fields<T: serde::de::DeserializeOwned + serde::Serialize>(e: &serde_json::Value) {
        let decoded: T = serde_json::from_value(e["examples"][0]["args"].clone())
            .unwrap_or_else(|err| panic!("{} example decode failed: {err}", e["path"]));
        let serialized = serde_json::to_value(decoded).unwrap();
        let actual: BTreeSet<_> = serialized.as_object().unwrap().keys().cloned().collect();
        let expected: BTreeSet<_> = e["inputSchema"]["properties"]
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect();
        assert_eq!(actual, expected, "{}", e["path"]);
        let desc = e["description"].as_str().unwrap();
        assert!(
            desc.encode_utf16().count() <= 400,
            "{}: description too long",
            e["path"]
        );
    }

    for e in &entries {
        match e["path"].as_str().unwrap() {
            "decision.request" => check_fields::<DecisionRequestArgs>(e),
            "task.read" => check_fields::<TaskReadArgs>(e),
            "task.cancel" => check_fields::<TaskCancelArgs>(e),
            "thread.search" => check_fields::<ThreadSearchArgs>(e),
            "thread.unwatch" => check_fields::<ThreadUnwatchArgs>(e),
            "thread.side_chat.create" => {
                check_fields::<goat2_host_ports::mcp::extra_dispatch::ThreadSideChatCreateArgs>(e)
            }
            "thread.pre_compact_fork" => {
                check_fields::<goat2_host_ports::mcp::extra_dispatch::ThreadPreCompactForkArgs>(e)
            }
            other => panic!("unexpected path in core_extra.json: {other}"),
        }
    }
}

fn make_thread_with_details(
    host: &Host,
    dir: &tempfile::TempDir,
    kind: ThreadKind,
    title: &str,
    project_id: Option<ProjectId>,
    branch: Option<&str>,
    answer_text: Option<&str>,
) -> ThreadId {
    let is_bot = kind == ThreadKind::Bot;
    let card = create_thread(
        host,
        None,
        NewThread {
            project_id,
            kind,
            side_chat_of: None,
            title: title.into(),
            bot_id: is_bot.then(|| goat2_contracts::BotId::new("bot-1")),
            parent: None,
            launched_by: None,
            engine: EngineConfig {
                additional_workspace_roots: None,
                interaction_mode: None,
                provider_instance_id: "codex".into(),
                model_selection: ModelSelection {
                    instance_id: "codex".into(),
                    model: "gpt-5.3-codex".into(),
                    options: None,
                },
                runtime_mode: RuntimeMode::Auto,
                cwd: dir.path().display().to_string(),
            },
            bot_work_kind: None,
        },
    )
    .unwrap();
    if let Some(branch_name) = branch {
        let ws = goat2_contracts::ThreadWorkspace {
            mode: goat2_contracts::ThreadEnvMode::Worktree,
            root: dir.path().display().to_string(),
            worktree_path: Some(dir.path().display().to_string()),
            branch: Some(branch_name.into()),
            base_ref: Some("goat2".into()),
            managed: true,
            preparation: None,
            note: None,
            repository: None,
            same_repository: None,
        };
        host.store()
            .append(
                &card.id,
                vec![LogEvent::ThreadChanged(Box::new(
                    goat2_contracts::ThreadChanged {
                        workspace: Some(Some(ws)),
                        ..Default::default()
                    },
                ))],
            )
            .unwrap();
    }
    if let Some(answer) = answer_text {
        host.store()
            .append(
                &card.id,
                vec![LogEvent::UserNotified(UserNotified {
                    work: None,
                    stall: None,
                    webhook: None,
                    run_id: None,
                    kind: NotifyKind::Ack,
                    text: answer.into(),
                    source: None,
                })],
            )
            .unwrap();
    }
    card.id
}

#[tokio::test]
async fn thread_list_emits_explicit_scope_counts_hint_and_bot_unbound_defaults() {
    let (dir, host, _parent_id, repo_user_caller) = make_host();

    // Populate threads across multiple projects.
    let alpha_1 = make_thread_with_details(
        &host,
        &dir,
        ThreadKind::User,
        "Alpha Build Fix",
        Some(ProjectId::new("proj-alpha")),
        Some("feat/alpha-fix"),
        Some(&format!(
            "First line summary: {}\nSecond line ignored",
            "a".repeat(220)
        )),
    );
    let beta_1 = make_thread_with_details(
        &host,
        &dir,
        ThreadKind::User,
        "Beta Deploy",
        Some(ProjectId::new("proj-beta")),
        Some("feat/beta"),
        Some("Deployed cleanly."),
    );
    let gamma_1 = make_thread_with_details(
        &host,
        &dir,
        ThreadKind::User,
        "Gamma Audit",
        Some(ProjectId::new("proj-gamma")),
        None,
        None,
    );

    // 1. Repo-bound user thread calling thread.list({}) stays launched_by_self,
    //    reports total=0, totalAllProjects>0, and gives a clear 1-line hint!
    let SurfaceResult::Ok {
        value: repo_default,
        ..
    } = host
        .mcp()
        .thread_list(&repo_user_caller, ThreadListArgs::default())
        .await
    else {
        panic!("repo default thread_list failed");
    };
    assert_eq!(repo_default["scope"], "launched_by_self");
    assert_eq!(repo_default["detail"], "summary");
    assert_eq!(repo_default["total"], 0);
    assert_eq!(repo_default["returned"], 0);
    assert!(repo_default["totalAllProjects"].as_u64().unwrap() >= 4);
    let hint = repo_default["hint"].as_str().expect("hint must be present");
    assert!(hint.contains("allProjects: true"), "{hint}");

    // 2. Repo-bound user thread passing explicit empty projectId gets scope="project" + hint.
    let SurfaceResult::Ok {
        value: empty_proj, ..
    } = host
        .mcp()
        .thread_list(
            &repo_user_caller,
            serde_json::from_value(json!({ "projectId": "proj-empty" })).unwrap(),
        )
        .await
    else {
        panic!("empty projectId thread_list failed");
    };
    assert_eq!(empty_proj["scope"], "project");
    assert_eq!(empty_proj["total"], 0);
    assert!(empty_proj["totalAllProjects"].as_u64().unwrap() >= 4);
    let proj_hint = empty_proj["hint"]
        .as_str()
        .expect("project hint must be present");
    assert!(proj_hint.contains("allProjects: true"), "{proj_hint}");

    // 3. Partial project scope (0 < total < totalAllProjects) also includes hint.
    let SurfaceResult::Ok {
        value: beta_only, ..
    } = host
        .mcp()
        .thread_list(
            &repo_user_caller,
            serde_json::from_value(json!({ "projectId": "proj-beta" })).unwrap(),
        )
        .await
    else {
        panic!("beta projectId thread_list failed");
    };
    assert_eq!(beta_only["scope"], "project");
    assert_eq!(beta_only["total"], 1);
    assert!(beta_only["totalAllProjects"].as_u64().unwrap() > 1);
    assert!(
        beta_only["hint"]
            .as_str()
            .unwrap()
            .contains("allProjects: true")
    );

    // 4. Bot thread (even when bound to its own project!) defaults to allProjects: true.
    let bot_id = make_thread_with_details(
        &host,
        &dir,
        ThreadKind::Bot,
        "GOAT Assistant Bot",
        Some(ProjectId::new("proj-bot-home")),
        None,
        None,
    );
    let bot_caller = Caller {
        process_generation: 1,
        thread_id: bot_id.clone(),
        run_id: RunId::new("run_bot_1"),
        kind: ThreadKind::Bot,
    };
    register_bot_fixture(&host, &bot_id);
    let SurfaceResult::Ok {
        value: bot_default, ..
    } = host
        .mcp()
        .thread_list(
            &bot_caller,
            serde_json::from_value(json!({ "includeFinished": true })).unwrap(),
        )
        .await
    else {
        panic!("bot default thread_list failed");
    };
    assert_eq!(bot_default["scope"], "all_projects");
    assert!(bot_default.get("hint").is_none(), "{bot_default}");
    assert_eq!(bot_default["total"], bot_default["totalAllProjects"]);
    let bot_ids: BTreeSet<&str> = bot_default["threads"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["threadId"].as_str().unwrap())
        .collect();
    assert!(bot_ids.contains(alpha_1.as_str()));
    assert!(bot_ids.contains(beta_1.as_str()));
    assert!(bot_ids.contains(gamma_1.as_str()));

    // Verify compact summary fields on alpha_1 (foldState, model, branch, lastAnsweredLine <= 160 chars).
    let alpha_row = bot_default["threads"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["threadId"] == alpha_1.as_str())
        .expect("alpha_1 row present");
    assert_eq!(alpha_row["projectId"], "proj-alpha");
    assert_eq!(alpha_row["foldState"], "finished");
    assert_eq!(alpha_row["model"], "gpt-5.3-codex");
    assert_eq!(alpha_row["branch"], "feat/alpha-fix");
    let answer_line = alpha_row["lastAnsweredLine"].as_str().unwrap();
    assert!(
        answer_line.chars().count() <= 160,
        "lastAnsweredLine exceeded 160 chars: {}",
        answer_line.chars().count()
    );
    assert!(!answer_line.contains('\n'));
    assert!(
        alpha_row.get("link").is_none(),
        "summary omits verbose link"
    );

    // 5. Bot can explicitly narrow with allProjects: false or projectId.
    let SurfaceResult::Ok {
        value: bot_narrow, ..
    } = host
        .mcp()
        .thread_list(
            &bot_caller,
            serde_json::from_value(json!({ "allProjects": false })).unwrap(),
        )
        .await
    else {
        panic!("bot allProjects:false failed");
    };
    assert_eq!(bot_narrow["scope"], "project");
    assert_eq!(bot_narrow["total"], 1);
    assert!(bot_narrow["hint"].is_string());

    // 6. Unbound/scratch user thread (project_id: None) defaults to all_projects.
    let scratch_id = make_thread_with_details(
        &host,
        &dir,
        ThreadKind::User,
        "Scratch Session",
        None,
        None,
        None,
    );
    let scratch_caller = Caller {
        process_generation: 1,
        thread_id: scratch_id,
        run_id: RunId::new("run_scratch_1"),
        kind: ThreadKind::User,
    };
    let SurfaceResult::Ok {
        value: scratch_list,
        ..
    } = host
        .mcp()
        .thread_list(&scratch_caller, ThreadListArgs::default())
        .await
    else {
        panic!("scratch default thread_list failed");
    };
    assert_eq!(scratch_list["scope"], "all_projects");
    assert!(scratch_list["total"].as_u64().unwrap() >= 5);

    // 7. Singular `status` filter and `detail: "full"` work; contradictory projectId + allProjects errors.
    let SurfaceResult::Ok {
        value: full_idle, ..
    } = host
        .mcp()
        .thread_list(
            &bot_caller,
            serde_json::from_value(json!({
                "allProjects": true,
                "status": "idle",
                "detail": "full",
                "limit": 5
            }))
            .unwrap(),
        )
        .await
    else {
        panic!("status + full detail failed");
    };
    assert_eq!(full_idle["detail"], "full");
    assert!(full_idle["threads"][0]["link"].is_string());

    let conflict = host
        .mcp()
        .thread_list(
            &bot_caller,
            serde_json::from_value(json!({
                "projectId": "proj-alpha",
                "allProjects": true
            }))
            .unwrap(),
        )
        .await;
    assert!(matches!(
        conflict,
        SurfaceResult::Error { ref error } if error.code == ErrorCode::InvalidRequest
    ));

    host.shutdown().await;
}

#[tokio::test]
async fn thread_list_budget_packing_stays_under_8kib_and_paginates_all_65_threads() {
    let (dir, host, _parent_id, caller) = make_host();
    let mut expected_ids = BTreeSet::new();
    expected_ids.insert(caller.thread_id.as_str().to_owned());

    for i in 0..64 {
        let proj = format!("proj-{}", i % 5);
        let title =
            format!("Investigation thread #{i:02} — diagnosing distributed MCP sync latency");
        let branch = format!("goat2_lane_{i:02}_pagination_verification");
        let answer = format!(
            "Completed verification pass #{i:02}: {}",
            "detailed-finding-".repeat(20)
        );
        let id = make_thread_with_details(
            &host,
            &dir,
            ThreadKind::User,
            &title,
            Some(ProjectId::new(proj)),
            Some(&branch),
            Some(&answer),
        );
        expected_ids.insert(id.as_str().to_owned());
    }
    assert_eq!(expected_ids.len(), 65);

    for detail in ["summary", "full"] {
        let mut visited = Vec::new();
        let mut cursor: Option<String> = None;
        let mut saw_budget_truncation = false;
        let mut pages = 0usize;

        loop {
            pages += 1;
            assert!(
                pages <= 65,
                "pagination loop exceeded thread count for {detail}"
            );
            let args: ThreadListArgs = serde_json::from_value(json!({
                "allProjects": true,
                "includeFinished": true,
                "detail": detail,
                "limit": 50,
                "cursor": cursor,
            }))
            .unwrap();
            let res = host.mcp().thread_list(&caller, args).await;
            let wrapped = crate::mcp::outbound::tool_result_with_cap(res, 8 * 1024).unwrap();
            assert_eq!(wrapped.is_error, Some(false));
            let content = serde_json::to_value(&wrapped.content).unwrap();
            let text = content[0]["text"].as_str().unwrap();
            assert!(
                text.len() < 8 * 1024,
                "{detail} page {pages} exceeded 8192 bytes: {}",
                text.len()
            );
            let parsed: serde_json::Value =
                serde_json::from_str(text).expect("valid JSON under 8 KiB");
            assert_eq!(parsed["status"], "ok", "{parsed}");
            assert!(
                parsed.get("preview").is_none(),
                "{detail} page {pages} must not fall back to outbound preview truncation: {parsed}"
            );
            let val = &parsed["value"];
            assert_eq!(val["scope"], "all_projects");
            assert_eq!(val["detail"], detail);
            assert_eq!(val["total"], 65);
            assert_eq!(val["totalAllProjects"], 65);
            let rows = val["threads"].as_array().unwrap();
            assert!(!rows.is_empty());
            assert_eq!(val["returned"].as_u64().unwrap() as usize, rows.len());
            if val["truncatedByBudget"] == true {
                saw_budget_truncation = true;
            }
            for row in rows {
                visited.push(row["threadId"].as_str().unwrap().to_owned());
            }
            if val["hasMore"] == false {
                assert!(val["nextCursor"].is_null());
                break;
            }
            cursor = Some(val["nextCursor"].as_str().expect("nextCursor").to_owned());
        }

        assert!(
            saw_budget_truncation,
            "{detail} mode with limit=50 over 65 threads should exercise budget packing"
        );
        let unique: BTreeSet<String> = visited.iter().cloned().collect();
        assert_eq!(
            visited.len(),
            unique.len(),
            "{detail} pagination returned duplicates"
        );
        assert_eq!(
            unique, expected_ids,
            "{detail} pagination missed or added threads"
        );
    }

    host.shutdown().await;
}

#[tokio::test]
async fn thread_search_bot_default_and_budget_pagination_under_8kib() {
    let (dir, host, _parent_id, _repo_caller) = make_host();
    let bot_id = make_thread_with_details(
        &host,
        &dir,
        ThreadKind::Bot,
        "Bot coordinator",
        Some(ProjectId::new("proj-bot")),
        None,
        None,
    );
    register_bot_fixture(&host, &bot_id);
    let bot_caller = Caller {
        process_generation: 1,
        thread_id: bot_id,
        run_id: RunId::new("run_bot_search"),
        kind: ThreadKind::Bot,
    };

    let mut expected_ids = BTreeSet::new();
    for i in 0..36 {
        let proj = format!("proj-search-{}", i % 4);
        let title = format!(
            "Pagination target #{i:02} — verifying clean cursor boundaries across projects"
        );
        let id = make_thread_with_details(
            &host,
            &dir,
            ThreadKind::User,
            &title,
            Some(ProjectId::new(proj)),
            Some("feat/search-budget"),
            Some(&"search-answer-content-".repeat(15)),
        );
        expected_ids.insert(id.as_str().to_owned());
    }

    // Bot searching WITHOUT allProjects defaults to all_projects and paginates strictly < 8 KiB!
    let mut visited = Vec::new();
    let mut cursor: Option<String> = None;
    let mut saw_budget_truncation = false;
    let mut pages = 0usize;
    loop {
        pages += 1;
        assert!(pages <= 40);
        let res = host
            .mcp()
            .thread_search(
                &bot_caller,
                ThreadSearchArgs {
                    query: "Pagination target".into(),
                    limit: Some(50),
                    cursor: cursor.clone(),
                    ..Default::default()
                },
            )
            .await;
        let wrapped = crate::mcp::outbound::tool_result_with_cap(res, 8 * 1024).unwrap();
        assert_eq!(wrapped.is_error, Some(false));
        let content = serde_json::to_value(&wrapped.content).unwrap();
        let text = content[0]["text"].as_str().unwrap();
        assert!(
            text.len() < 8 * 1024,
            "thread.search page {pages} exceeded 8192 bytes: {}",
            text.len()
        );
        let parsed: serde_json::Value = serde_json::from_str(text).unwrap();
        assert_eq!(parsed["status"], "ok");
        assert!(parsed.get("preview").is_none());
        let val = &parsed["value"];
        assert_eq!(val["scope"], "all_projects");
        assert_eq!(val["detail"], "summary");
        assert_eq!(val["total"], 36);
        let hits = val["hits"].as_array().unwrap();
        assert!(!hits.is_empty());
        assert_eq!(val["returned"].as_u64().unwrap() as usize, hits.len());
        if val["truncatedByBudget"] == true {
            saw_budget_truncation = true;
        }
        for hit in hits {
            visited.push(hit["threadId"].as_str().unwrap().to_owned());
        }
        if val["hasMore"] == false {
            assert!(val["nextCursor"].is_null());
            break;
        }
        cursor = Some(val["nextCursor"].as_str().unwrap().to_owned());
    }

    assert!(saw_budget_truncation);
    let unique: BTreeSet<String> = visited.iter().cloned().collect();
    assert_eq!(visited.len(), unique.len(), "duplicate search hits");
    assert_eq!(unique, expected_ids, "missing search hits");

    host.shutdown().await;
}

#[tokio::test]
async fn outside_client_send_organize_and_interrupt_serialize_with_target_mode_raise() {
    use crate::core::actor::{Msg, NewInput};
    use goat2_contracts::InputSource;

    let (_dir, host, _parent_id, _parent_caller) = make_host();
    let cwd = std::env::temp_dir().display().to_string();
    let target = create_thread(
        &host,
        None,
        NewThread {
            project_id: None,
            kind: ThreadKind::User,
            side_chat_of: None,
            title: "Target Thread".into(),
            bot_id: None,
            parent: None,
            launched_by: None,
            engine: EngineConfig {
                additional_workspace_roots: None,
                interaction_mode: None,
                provider_instance_id: "codex".into(),
                model_selection: goat2_contracts::ModelSelection {
                    instance_id: "codex".into(),
                    model: "gpt-test".into(),
                    options: None,
                },
                runtime_mode: goat2_contracts::RuntimeMode::ApprovalRequired,
                cwd,
            },
            bot_work_kind: None,
        },
    )
    .expect("create target thread");

    let ceiling = goat2_contracts::RuntimeMode::ApprovalRequired;
    let selection = target.engine.model_selection.clone();

    // Queue a SwitchProvider raising runtime_mode to FullAccess directly ahead of
    // InputWithCeiling, OrganizeWithCeiling, and InterruptWithCeiling on the SAME target
    // actor mailbox so the actor processes them back-to-back with zero sleep.
    let (sw_tx, sw_rx) = tokio::sync::oneshot::channel();
    let (in_tx, in_rx) = tokio::sync::oneshot::channel();
    let (org_tx, org_rx) = tokio::sync::oneshot::channel();
    let (int_tx, int_rx) = tokio::sync::oneshot::channel();

    assert!(host.send(
        &target.id,
        Msg::SwitchProvider {
            selection,
            defer_if_busy: false,
            runtime_mode: Some(goat2_contracts::RuntimeMode::FullAccess),
            follow_up_mode: None,
            reply: sw_tx,
        },
    ));
    assert!(host.send(
        &target.id,
        Msg::InputWithCeiling(
            NewInput {
                context_records: Vec::new(),
                caller_run: None,
                from: InputSource::System,
                created_by: Some(goat2_contracts::Actor::Agent),
                sender_thread_id: None,
                creation_source: Some(goat2_contracts::CreationSource::Mcp),
                kind: None,
                source: None,
                request_hash: None,
                target_boundary: None,
                text: "should be refused after mode raise".into(),
                attachments: Vec::new(),
                mode: None,
                client_request_id: "race-send-1".into(),
                model_override: None,
                quoted_message: None,
                trigger: None,
            },
            ceiling.clone(),
            in_tx,
        ),
    ));
    assert!(host.send(
        &target.id,
        Msg::OrganizeWithCeiling(
            crate::thread_actions::OrganizeOp::Settle {
                settled_at: None,
                expected_latest_run_id: None,
            },
            ceiling.clone(),
            org_tx,
        ),
    ));
    assert!(host.send(
        &target.id,
        Msg::InterruptWithCeiling {
            run_id: None,
            hold: false,
            reason: Some("race interrupt".into()),
            stopped_by: None,
            ceiling: ceiling.clone(),
            reply: int_tx,
        },
    ));

    sw_rx.await.unwrap().expect("switch raised mode");
    let send_err = in_rx.await.unwrap().expect_err("input must be refused");
    assert_eq!(
        send_err.code,
        crate::api::Reason::RuntimeModeEscalationDenied
    );
    let org_err = org_rx.await.unwrap().expect_err("organize must be refused");
    assert_eq!(
        org_err.code,
        crate::api::Reason::RuntimeModeEscalationDenied
    );
    let int_err = int_rx
        .await
        .unwrap()
        .expect_err("interrupt must be refused");
    assert_eq!(
        int_err.code,
        crate::api::Reason::RuntimeModeEscalationDenied
    );

    // Pin/Archive atomic write-lock path also refuses after mode raise.
    let pin_res = host.apply_outside_client_organize(
        &target.id,
        goat2_contracts::ThreadOrganizeInput::Pin {
            thread_id: Some(target.id.clone()),
            client_request_id: None,
            host: None,
        },
        &ceiling,
    );
    match pin_res {
        SurfaceResult::Error { error } => {
            assert_eq!(error.code, ErrorCode::PermissionDenied);
            assert_eq!(error.reason, "runtime_mode_escalation_denied");
        }
        other => panic!("expected runtime_mode_escalation_denied, got {other:?}"),
    }

    // Verify zero InputAccepted or pin/settle events landed in the target thread log.
    let lines = host.store().read_after(&target.id, 0).unwrap();
    assert!(
        !lines
            .iter()
            .any(|l| matches!(l.event, LogEvent::InputAccepted(_))),
        "no input may be admitted after runtime mode raise"
    );
    let final_card = host.store().card(&target.id).unwrap();
    assert_eq!(
        final_card.engine.runtime_mode,
        goat2_contracts::RuntimeMode::FullAccess
    );
    assert!(final_card.pinned_at.is_none());
    assert!(final_card.settled_at.is_none());

    host.shutdown().await;
}

#[tokio::test]
async fn outside_client_interrupt_serializes_with_change_thread_and_fence_await() {
    use crate::api::WsHost;
    use crate::core::actor::{Msg, NewInput};
    use crate::engine::fake::{FakeCall, FakeEngine, FakeScript};
    use goat2_contracts::{InputSource, RuntimeMode};

    let dir = tempfile::tempdir().unwrap();
    let store: Arc<dyn ThreadStore> = Arc::new(LaneAStore::open(dir.path()).expect("open store").0);
    let opts = HostOptions::new(
        dir.path().to_path_buf(),
        1,
        "ui-token".into(),
        dir.path().display().to_string(),
    );
    let fake = Arc::new(FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    }));
    let stall = StallRecorder::open(dir.path()).unwrap();
    let host = Host::open(opts, store, fake.clone(), stall).unwrap();

    let make_running_thread = |title: &str| {
        create_thread(
            &host,
            None,
            NewThread {
                project_id: None,
                kind: ThreadKind::User,
                side_chat_of: None,
                title: title.into(),
                bot_id: None,
                parent: None,
                launched_by: None,
                engine: EngineConfig {
                    additional_workspace_roots: None,
                    interaction_mode: None,
                    provider_instance_id: "codex".into(),
                    model_selection: goat2_contracts::ModelSelection {
                        instance_id: "codex".into(),
                        model: "gpt-test".into(),
                        options: None,
                    },
                    runtime_mode: RuntimeMode::ApprovalRequired,
                    cwd: dir.path().display().to_string(),
                },
                bot_work_kind: None,
            },
        )
        .expect("create target thread")
    };

    let start_run = |tid: ThreadId, req_id: &str| {
        let h = host.clone();
        let req = req_id.to_owned();
        async move {
            let (tx, rx) = tokio::sync::oneshot::channel();
            assert!(h.send(
                &tid,
                Msg::Input(
                    NewInput {
                        context_records: Vec::new(),
                        caller_run: None,
                        from: InputSource::User,
                        created_by: None,
                        sender_thread_id: None,
                        creation_source: None,
                        kind: None,
                        source: None,
                        request_hash: None,
                        target_boundary: None,
                        text: "start active turn".into(),
                        attachments: Vec::new(),
                        mode: None,
                        client_request_id: req,
                        model_override: None,
                        quoted_message: None,
                        trigger: None,
                    },
                    tx,
                ),
            ));
            rx.await.unwrap().expect("input accepted");
            tokio::time::timeout(std::time::Duration::from_secs(5), async {
                loop {
                    if h.runtime_of(&tid).is_some_and(|rt| rt.active_run.is_some()) {
                        break;
                    }
                    // discipline-allow: test-fixed-sleep moved unchanged from core/mcp_ops.rs
                    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
                }
            })
            .await
            .expect("turn became active");
        }
    };

    // 1. Direct `Command::ChangeThread` raising runtime_mode to FullAccess serializes through
    //    the target thread actor (`Msg::ChangeThread`), so an outside-client interrupt with
    //    ApprovalRequired ceiling is refused and leaves the active run untouched.
    let t_cmd = make_running_thread("ChangeThread Interrupt Target");
    start_run(t_cmd.id.clone(), "int-race-cmd-start").await;

    let change_cmd: crate::api::Command = serde_json::from_value(serde_json::json!({
        "type": "change_thread",
        "reqId": "req-raise",
        "clientRequestId": "raise-mode-cmd-1",
        "threadId": t_cmd.id,
        "runtimeMode": "full-access"
    }))
    .unwrap();
    host.command(change_cmd)
        .await
        .expect("change_thread raised mode");

    let err = host
        .interrupt_thread_with_ceiling(
            crate::api::InterruptArgs {
                thread_id: t_cmd.id.clone(),
                run_id: None,
                reason: Some("should be refused after ChangeThread".into()),
                stop_cascade: false,
                stopped_by: None,
                client_request_id: None,
            },
            false,
            RuntimeMode::ApprovalRequired,
        )
        .await
        .expect_err("interrupt must be refused after ChangeThread mode raise");
    assert_eq!(err.code, crate::api::Reason::RuntimeModeEscalationDenied);
    assert!(!host.runtime_of(&t_cmd.id).unwrap().stopping);
    assert!(host.runtime_of(&t_cmd.id).unwrap().active_run.is_some());

    // 2. Race across `fence.lock_owned().await` inside `interrupt_with_ceiling`: hold the
    //    screen fence while `InterruptWithCeiling` enters while mode is ApprovalRequired,
    //    raise runtime_mode via store append before releasing the fence, and verify the
    //    post-await ceiling check refuses BEFORE setting `stopping` or interrupting the run.
    let t_fence = make_running_thread("Fence Await Interrupt Target");
    start_run(t_fence.id.clone(), "int-race-fence-start").await;

    let fence = host.fence_lock(&t_fence.id);
    let fence_guard = fence.lock_owned().await;

    let (int_tx, int_rx) = tokio::sync::oneshot::channel();
    assert!(host.send(
        &t_fence.id,
        Msg::InterruptWithCeiling {
            run_id: None,
            hold: false,
            reason: Some("race across fence await".into()),
            stopped_by: None,
            ceiling: RuntimeMode::ApprovalRequired,
            reply: int_tx,
        },
    ));
    // Let the actor dequeue InterruptWithCeiling and park on `fence.lock_owned().await`.
    for _ in 0..8 {
        tokio::task::yield_now().await;
    }
    // Raise mode while the interrupt is parked on the fence lock.
    host.append(
        &t_fence.id,
        vec![LogEvent::ThreadChanged(Box::new(
            goat2_contracts::ThreadChanged {
                runtime_mode: Some(RuntimeMode::FullAccess),
                ..Default::default()
            },
        ))],
    )
    .expect("raise mode during fence await");
    drop(fence_guard);

    let err = int_rx
        .await
        .unwrap()
        .expect_err("post-await ceiling check must refuse interrupt");
    assert_eq!(err.code, crate::api::Reason::RuntimeModeEscalationDenied);
    assert!(
        !host.runtime_of(&t_fence.id).unwrap().stopping,
        "refused interrupt must not set runtime stopping flag"
    );
    assert!(
        host.runtime_of(&t_fence.id).unwrap().active_run.is_some(),
        "refused interrupt must not terminate the active run"
    );
    assert!(
        !fake.calls().iter().any(|call| matches!(
            call,
            FakeCall::Interrupt { thread_id, .. }
                if *thread_id == t_cmd.id || *thread_id == t_fence.id
        )),
        "engine interrupt must never be sent after runtime mode raise"
    );

    host.shutdown().await;
}

#[tokio::test]
async fn watch_for_inbox_is_tracked_aborted_on_shutdown_and_refused_after_shutdown() {
    use crate::engine::fake::{FakeEngine, FakeScript};
    use goat2_contracts::{InputId, RuntimeMode};

    let dir = tempfile::tempdir().unwrap();
    let store: Arc<dyn ThreadStore> = Arc::new(LaneAStore::open(dir.path()).expect("open store").0);
    let opts = HostOptions::new(
        dir.path().to_path_buf(),
        1,
        "ui-token".into(),
        dir.path().display().to_string(),
    );
    let fake = Arc::new(FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    }));
    let stall = StallRecorder::open(dir.path()).unwrap();
    let host = Host::open(opts.clone(), store, fake, stall).unwrap();

    let thread = create_thread(
        &host,
        None,
        NewThread {
            project_id: None,
            kind: ThreadKind::User,
            side_chat_of: None,
            title: "Inbox Watch Shutdown".into(),
            bot_id: None,
            parent: None,
            launched_by: None,
            engine: EngineConfig {
                additional_workspace_roots: None,
                interaction_mode: None,
                provider_instance_id: "codex".into(),
                model_selection: goat2_contracts::ModelSelection {
                    instance_id: "codex".into(),
                    model: "gpt-test".into(),
                    options: None,
                },
                runtime_mode: RuntimeMode::ApprovalRequired,
                cwd: dir.path().display().to_string(),
            },
            bot_work_kind: None,
        },
    )
    .expect("create target thread");

    let tasks_before = host.mcp().tracked_tasks();
    let owner = ThreadId::from("client:tok-inbox-shutdown");
    let input = InputId::from("in-shutdown-1");
    let watch = host
        .mcp()
        .watch_for_inbox(&owner, &thread.id, &input, 0)
        .expect("watch_for_inbox started");
    assert_eq!(watch, crate::api::InboxWatch::Started);
    assert!(
        host.mcp().tracked_tasks() > tasks_before,
        "watch_for_inbox must register its spawned task in host.inner.tasks"
    );

    // Shutting down must abort & drain the watch task so `Host` (and `store.lock`) drops cleanly.
    host.shutdown().await;

    // Calling watch_for_inbox after shutdown must not spawn any new task.
    let tasks_after_shutdown = host.mcp().tracked_tasks();
    let post_shutdown =
        host.mcp()
            .watch_for_inbox(&owner, &thread.id, &InputId::from("in-shutdown-after"), 0);
    assert!(
        post_shutdown.is_err(),
        "watch_for_inbox after shutdown must refuse without spawning: {post_shutdown:?}"
    );
    assert_eq!(
        host.mcp().tracked_tasks(),
        tasks_after_shutdown,
        "watch_for_inbox after shutdown must not track or spawn any task"
    );

    // Drop the local `Host` handle; if a detached watch_for_inbox task leaked an `Arc<Inner>`,
    // reopening the store at the same data_dir immediately would fail on `store.lock`.
    drop(host);
    let reopened = LaneAStore::open(dir.path());
    assert!(
        reopened.is_ok(),
        "reopening store after host.shutdown() + drop must succeed (no leaked watch_for_inbox holding Host): {:?}",
        reopened.err()
    );
}

#[tokio::test]
async fn p2_2_refresh_send_inbox_reattaches_local_external_mailbox_watcher_after_restart() {
    use crate::api::McpHost as _;
    use crate::auth::{
        ACTIVE_OUTSIDE_CLIENT, ClientTokenMode, CreateClientTokenRequest,
        SCOPE_ORCHESTRATION_OPERATE, SCOPE_ORCHESTRATION_READ,
    };
    use crate::core::external_mailbox::MAILBOX_PAGE_MAX_BYTES;
    use crate::engine::fake::{FakeEngine, FakeScript};
    use goat2_contracts::{
        InputAccepted, InputId, InputSource, ItemCompleted, ItemId, LogEvent, MessageId,
        RunFinished, RunId, RunOutcome, RunStarted, RuntimeMode, TurnItem, TurnItemBody,
        TurnItemStatus,
    };
    use std::time::Duration;

    let dir = tempfile::tempdir().unwrap();
    let store: Arc<dyn ThreadStore> = Arc::new(LaneAStore::open(dir.path()).expect("open store").0);
    let opts = HostOptions::new(
        dir.path().to_path_buf(),
        1,
        "ui-token".into(),
        dir.path().display().to_string(),
    );
    let fake = Arc::new(FakeEngine::new(FakeScript::default()));
    let stall = StallRecorder::open(dir.path()).unwrap();
    let host = Host::open(opts, store, fake, stall).unwrap();

    let thread = create_thread(
        &host,
        None,
        NewThread {
            project_id: None,
            kind: ThreadKind::User,
            side_chat_of: None,
            title: "Replay After Restart".into(),
            bot_id: None,
            parent: None,
            launched_by: None,
            engine: EngineConfig {
                additional_workspace_roots: None,
                interaction_mode: None,
                provider_instance_id: "codex".into(),
                model_selection: goat2_contracts::ModelSelection {
                    instance_id: "codex".into(),
                    model: "gpt-test".into(),
                    options: None,
                },
                runtime_mode: RuntimeMode::FullAccess,
                cwd: dir.path().display().to_string(),
            },
            bot_work_kind: None,
        },
    )
    .expect("create target thread");

    let created = host
        .secrets_state()
        .client_tokens()
        .create(CreateClientTokenRequest {
            label: "ext-replay".into(),
            mode: Some(ClientTokenMode::FullAccess),
            scopes: Some(vec![
                SCOPE_ORCHESTRATION_READ.to_owned(),
                SCOPE_ORCHESTRATION_OPERATE.to_owned(),
            ]),
            ttl_secs: Some(3600),
        })
        .unwrap();
    let grant = host
        .secrets_state()
        .client_tokens()
        .verify(&created.token)
        .unwrap();
    let caller = Caller {
        process_generation: 1,
        thread_id: ThreadId::new(format!("client:{}", grant.token_id)),
        run_id: RunId::new("client"),
        kind: ThreadKind::User,
    };

    let now = crate::core::external_mailbox::now_unix_ms();
    let reg = host
        .mcp_state()
        .external_mailboxes()
        .register(&grant.token_id, Some("replay-peer"), None, Some(3600), now)
        .unwrap();

    // Simulate a thread input + final assistant reply persisted in the log while no watcher
    // was alive (as happens across a `goat2-host` restart).
    let input_id = InputId::new("in_replay_restart_1");
    let run_id = RunId::new("run_replay_restart_1");
    let before_seq = host.store().card(&thread.id).map_or(0, |c| c.applied_seq);
    host.append(
        &thread.id,
        vec![
            LogEvent::InputAccepted(InputAccepted {
                input_id: input_id.clone(),
                client_request_id: "mcp:client:send:key-1".into(),
                from: InputSource::System,
                created_by: Some(goat2_contracts::Actor::Agent),
                sender_thread_id: None,
                creation_source: Some(goat2_contracts::CreationSource::Mcp),
                kind: None,
                source: None,
                request_hash: None,
                starts_run: true,
                text: "ping after restart".into(),
                attachments: Vec::new(),
                context_records: Vec::new(),
                mode: crate::core::actor::agent_send_mode(None).unwrap(),
                model_override: None,
                quoted_message: None,
                trigger: None,
            }),
            LogEvent::RunStarted(RunStarted {
                run_id: run_id.clone(),
                input_ids: vec![input_id.clone()],
                generation: 1,
                engine_ref: None,
            }),
            LogEvent::ItemCompleted(Box::new(ItemCompleted {
                run_id: run_id.clone(),
                item: TurnItem {
                    id: ItemId::new("msg_replay_1"),
                    thread_id: thread.id.clone(),
                    run_id: Some(run_id.clone()),
                    provider_thread_id: None,
                    provider_turn_id: None,
                    native_item_ref: None,
                    parent_item_id: None,
                    ordinal: 1,
                    status: TurnItemStatus::Completed,
                    title: None,
                    started_at: None,
                    completed_at: None,
                    updated_at: "2026-12-07T00:00:00Z".into(),
                    body: TurnItemBody::AssistantMessage {
                        phase: None,
                        delivery: None,
                        message_id: MessageId::new("msg_replay_1"),
                        text: "replayed final answer after restart".into(),
                        attachments: None,
                        streaming: false,
                    },
                },
                engine_locator: None,
                blob: None,
                full_item: None,
            })),
            LogEvent::RunFinished(RunFinished {
                run_id: run_id.clone(),
                outcome: RunOutcome::Completed,
                reason: None,
                stopped_by: None,
                token_usage: None,
                model_unavailable: None,
            }),
        ],
    )
    .unwrap();

    // Replay cached keyed `thread.send` outcome (even without `inbox` field, and also with it)
    // through `refresh_send_inbox`.
    let cached = SurfaceResult::ok(json!({
        "threadId": thread.id,
        "inputId": input_id,
        "baselineSeq": before_seq,
        "replyTo": reg.peer_id,
    }));
    let _ = ACTIVE_OUTSIDE_CLIENT
        .scope(
            Some(grant.clone()),
            host.mcp().refresh_send_inbox(&caller, cached),
        )
        .await;

    let mut delivered = false;
    for _ in 0..40 {
        let page = host
            .mcp_state()
            .external_mailboxes()
            .read(
                &grant.token_id,
                &reg.peer_id,
                &reg.mailbox_token,
                0,
                Some(10),
                MAILBOX_PAGE_MAX_BYTES,
                crate::core::external_mailbox::now_unix_ms(),
            )
            .unwrap();
        if page
            .messages
            .iter()
            .any(|m| m.text.contains("replayed final answer after restart"))
        {
            delivered = true;
            break;
        }
        // discipline-allow: test-fixed-sleep moved unchanged from core/mcp_ops.rs
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    host.shutdown().await;
    assert!(
        delivered,
        "refresh_send_inbox must re-attach watch_for_external_mailbox for keyed replyTo replay after restart"
    );
}

#[tokio::test]
async fn p2_2_refresh_send_inbox_reattaches_remote_watcher_and_enforces_token_ownership() {
    use crate::api::McpHost as _;
    use crate::auth::{
        ACTIVE_OUTSIDE_CLIENT, ClientTokenMode, CreateClientTokenRequest,
        SCOPE_ORCHESTRATION_OPERATE, SCOPE_ORCHESTRATION_READ,
    };
    use crate::engine::fake::{FakeEngine, FakeScript};
    use goat2_contracts::RunId;

    let dir = tempfile::tempdir().unwrap();
    let store: Arc<dyn ThreadStore> = Arc::new(LaneAStore::open(dir.path()).expect("open store").0);
    let opts = HostOptions::new(
        dir.path().to_path_buf(),
        1,
        "ui-token".into(),
        dir.path().display().to_string(),
    );
    let fake = Arc::new(FakeEngine::new(FakeScript::default()));
    let stall = StallRecorder::open(dir.path()).unwrap();
    let host = Host::open(opts, store, fake, stall).unwrap();

    let owner_created = host
        .secrets_state()
        .client_tokens()
        .create(CreateClientTokenRequest {
            label: "owner-remote".into(),
            mode: Some(ClientTokenMode::FullAccess),
            scopes: Some(vec![
                SCOPE_ORCHESTRATION_READ.to_owned(),
                SCOPE_ORCHESTRATION_OPERATE.to_owned(),
            ]),
            ttl_secs: Some(3600),
        })
        .unwrap();
    let owner_grant = host
        .secrets_state()
        .client_tokens()
        .verify(&owner_created.token)
        .unwrap();
    let owner_caller = Caller {
        process_generation: 1,
        thread_id: ThreadId::new(format!("client:{}", owner_grant.token_id)),
        run_id: RunId::new("client"),
        kind: ThreadKind::User,
    };

    let other_created = host
        .secrets_state()
        .client_tokens()
        .create(CreateClientTokenRequest {
            label: "other-remote".into(),
            mode: Some(ClientTokenMode::FullAccess),
            scopes: Some(vec![
                SCOPE_ORCHESTRATION_READ.to_owned(),
                SCOPE_ORCHESTRATION_OPERATE.to_owned(),
            ]),
            ttl_secs: Some(3600),
        })
        .unwrap();
    let other_grant = host
        .secrets_state()
        .client_tokens()
        .verify(&other_created.token)
        .unwrap();
    let other_caller = Caller {
        process_generation: 1,
        thread_id: ThreadId::new(format!("client:{}", other_grant.token_id)),
        run_id: RunId::new("client"),
        kind: ThreadKind::User,
    };

    let now = crate::core::external_mailbox::now_unix_ms();
    let reg = host
        .mcp_state()
        .external_mailboxes()
        .register(
            &owner_grant.token_id,
            Some("remote-replay"),
            None,
            Some(3600),
            now,
        )
        .unwrap();

    // Remote thread.send result has `host` + `replyTo` and NO `inbox` field.
    let remote_cached = SurfaceResult::ok(json!({
        "threadId": "thr_remote_99",
        "inputId": "in_remote_99",
        "baselineSeq": 7,
        "host": "peer-remote-alpha",
        "replyTo": reg.peer_id,
    }));

    // 1. Wrong MCP client token MUST NOT attach a remote watcher.
    let tasks_before_rogue = host.mcp().tracked_tasks();
    let _ = ACTIVE_OUTSIDE_CLIENT
        .scope(
            Some(other_grant),
            host.mcp()
                .refresh_send_inbox(&other_caller, remote_cached.clone()),
        )
        .await;
    assert_eq!(
        host.mcp().tracked_tasks(),
        tasks_before_rogue,
        "cross-token replay must not spawn a remote external mailbox watcher"
    );

    // 2. If the exact (peer_id, host_key, thread_id, input_id) watcher is already active,
    //    refresh_send_inbox must deduplicate and spawn 0 extra tasks.
    let pre_guard = host
        .mcp_state()
        .external_mailboxes()
        .acquire_watcher(
            reg.peer_id.clone(),
            "peer-remote-alpha",
            "thr_remote_99",
            "in_remote_99",
        )
        .unwrap();
    let tasks_while_held = host.mcp().tracked_tasks();
    let _ = ACTIVE_OUTSIDE_CLIENT
        .scope(
            Some(owner_grant.clone()),
            host.mcp()
                .refresh_send_inbox(&owner_caller, remote_cached.clone()),
        )
        .await;
    assert_eq!(
        host.mcp().tracked_tasks(),
        tasks_while_held,
        "active watcher dedup guard must prevent duplicate remote watcher spawn"
    );
    drop(pre_guard);

    // 3. After restart (no active watcher guard), owner replay MUST spawn the remote watcher
    //    even though `inbox` is absent!
    let tasks_before_owner = host.mcp().tracked_tasks();
    let _ = ACTIVE_OUTSIDE_CLIENT
        .scope(
            Some(owner_grant),
            host.mcp().refresh_send_inbox(&owner_caller, remote_cached),
        )
        .await;
    assert_eq!(
        host.mcp().tracked_tasks(),
        tasks_before_owner + 1,
        "owner remote replay without `inbox` must re-attach watch_remote_for_external_mailbox"
    );

    host.shutdown().await;
}

#[tokio::test]
async fn p1_5_and_p2_3b_remote_watch_needs_human_backoff_early_exit_and_long_peer_host() {
    use crate::core::external_mailbox::MAILBOX_PAGE_MAX_BYTES;
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::mcp::remote_dispatch::{
        REMOTE_MAILBOX_NEEDS_HUMAN_BACKOFF_INITIAL, REMOTE_MAILBOX_NEEDS_HUMAN_BACKOFF_MAX,
        RemoteMailboxWatchConfig, RemoteMailboxWatchTarget, run_remote_external_mailbox_watch_loop,
    };
    use goat2_contracts::InputId;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    let dir = tempfile::tempdir().unwrap();
    let store: Arc<dyn ThreadStore> = Arc::new(LaneAStore::open(dir.path()).expect("open store").0);
    let opts = HostOptions::new(
        dir.path().to_path_buf(),
        1,
        "ui-token".into(),
        dir.path().display().to_string(),
    );
    let fake = Arc::new(FakeEngine::new(FakeScript::default()));
    let stall = StallRecorder::open(dir.path()).unwrap();
    let host = Host::open(opts, store, fake, stall).unwrap();

    let now = crate::core::external_mailbox::now_unix_ms();
    let reg = host
        .mcp_state()
        .external_mailboxes()
        .register("tok_remote_w", Some("remote-w"), None, Some(3600), now)
        .unwrap();
    let thread = ThreadId::new("thr_remote_backoff");
    let input = InputId::new("in_remote_backoff");

    // 1. `outcome: "needs_human"` backs off cleanly (<= 2 calls in 250ms, never a tight hot-loop).
    let ok_calls = Arc::new(AtomicUsize::new(0));
    let ok_calls_ref = ok_calls.clone();
    run_remote_external_mailbox_watch_loop(
        &host,
        RemoteMailboxWatchTarget {
            peer_host: "peer-needs-human",
            peer_id: &reg.peer_id,
            remote_thread: &thread,
            remote_input: &input,
            after_seq: 0,
            cfg: RemoteMailboxWatchConfig {
                max_total: Duration::from_millis(250),
                needs_human_initial_backoff: Duration::from_millis(120),
                needs_human_max_backoff: Duration::from_millis(250),
            },
        },
        move |_cursor| {
            let c = ok_calls_ref.clone();
            async move {
                c.fetch_add(1, Ordering::SeqCst);
                SurfaceResult::ok(json!({ "outcome": "needs_human", "nextAfterSeq": 1 }))
            }
        },
    )
    .await;
    let ok_count = ok_calls.load(Ordering::SeqCst);
    assert!(
        (1..=2).contains(&ok_count),
        "expected 1..=2 polls in 250ms on outcome=needs_human, got {ok_count}"
    );

    // 2. `SurfaceResult::NeedsHuman` with production constants (2s -> 5s) polls <= 1 time in 250ms.
    let variant_calls = Arc::new(AtomicUsize::new(0));
    let variant_calls_ref = variant_calls.clone();
    run_remote_external_mailbox_watch_loop(
        &host,
        RemoteMailboxWatchTarget {
            peer_host: "peer-needs-human-variant",
            peer_id: &reg.peer_id,
            remote_thread: &thread,
            remote_input: &input,
            after_seq: 0,
            cfg: RemoteMailboxWatchConfig {
                max_total: Duration::from_millis(250),
                needs_human_initial_backoff: REMOTE_MAILBOX_NEEDS_HUMAN_BACKOFF_INITIAL,
                needs_human_max_backoff: REMOTE_MAILBOX_NEEDS_HUMAN_BACKOFF_MAX,
            },
        },
        move |_cursor| {
            let c = variant_calls_ref.clone();
            async move {
                c.fetch_add(1, Ordering::SeqCst);
                SurfaceResult::NeedsHuman {
                    handoff: crate::api::Handoff {
                        handoff_id: "req_1".into(),
                        approval: None,
                        kind: "approval".into(),
                        title: "approval needed".into(),
                        state: "pending".into(),
                        expires_at: None,
                        target_path: "thread.wait".into(),
                    },
                    next: None,
                    cell_abort: None,
                }
            }
        },
    )
    .await;
    assert_eq!(
        variant_calls.load(Ordering::SeqCst),
        1,
        "production 2s..5s backoff must allow only 1 NeedsHuman poll in 250ms"
    );

    // 3. P2-3 Part B: 80-char `peer_host` remote auto-reply succeeds without hitting the
    //    128-char clientRequestId limit or silently dropping the reply!
    let long_host = "h".repeat(80);
    let long_thread = ThreadId::new("thr_very_long_remote_thread_identifier_1234567890");
    let long_input = InputId::new("in_very_long_remote_input_identifier_1234567890");
    run_remote_external_mailbox_watch_loop(
        &host,
        RemoteMailboxWatchTarget {
            peer_host: &long_host,
            peer_id: &reg.peer_id,
            remote_thread: &long_thread,
            remote_input: &long_input,
            after_seq: 0,
            cfg: RemoteMailboxWatchConfig {
                max_total: Duration::from_secs(2),
                needs_human_initial_backoff: Duration::from_millis(50),
                needs_human_max_backoff: Duration::from_millis(100),
            },
        },
        |_cursor| async {
            SurfaceResult::ok(json!({
                "outcome": "replied",
                "replyText": "remote reply from 80-char peer host",
                "nextAfterSeq": 2,
            }))
        },
    )
    .await;
    let page = host
        .mcp_state()
        .external_mailboxes()
        .read(
            "tok_remote_w",
            &reg.peer_id,
            &reg.mailbox_token,
            0,
            Some(10),
            MAILBOX_PAGE_MAX_BYTES,
            crate::core::external_mailbox::now_unix_ms(),
        )
        .unwrap();
    assert_eq!(page.messages.len(), 1);
    assert_eq!(page.messages[0].from_host, long_host);
    assert_eq!(page.messages[0].text, "remote reply from 80-char peer host");

    // 4. Closing the mailbox causes the remote watch loop to exit early (well before 5s).
    let close_calls = Arc::new(AtomicUsize::new(0));
    let close_calls_ref = close_calls.clone();
    let host_for_close = host.clone();
    let peer_for_close = reg.peer_id.clone();
    let tok_for_close = reg.mailbox_token.clone();
    let started = tokio::time::Instant::now();
    run_remote_external_mailbox_watch_loop(
        &host,
        RemoteMailboxWatchTarget {
            peer_host: "peer-close-early",
            peer_id: &reg.peer_id,
            remote_thread: &thread,
            remote_input: &input,
            after_seq: 0,
            cfg: RemoteMailboxWatchConfig {
                max_total: Duration::from_secs(5),
                needs_human_initial_backoff: Duration::from_millis(30),
                needs_human_max_backoff: Duration::from_millis(60),
            },
        },
        move |_cursor| {
            let c = close_calls_ref.clone();
            let h = host_for_close.clone();
            let p = peer_for_close.clone();
            let t = tok_for_close.clone();
            async move {
                if c.fetch_add(1, Ordering::SeqCst) == 0 {
                    let _ = h.mcp_state().external_mailboxes().close(
                        "tok_remote_w",
                        &p,
                        &t,
                        crate::core::external_mailbox::now_unix_ms(),
                    );
                }
                SurfaceResult::ok(json!({ "outcome": "needs_human" }))
            }
        },
    )
    .await;
    assert_eq!(close_calls.load(Ordering::SeqCst), 1);
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "closed mailbox must terminate remote watcher promptly, elapsed={:?}",
        started.elapsed()
    );

    // 5. After host.shutdown(), remote watch loop exits immediately with 0 polls.
    let reg2 = host
        .mcp_state()
        .external_mailboxes()
        .register("tok_remote_w", Some("remote-w2"), None, Some(3600), now)
        .unwrap();
    host.shutdown().await;
    let post_shutdown_calls = Arc::new(AtomicUsize::new(0));
    let post_shutdown_ref = post_shutdown_calls.clone();
    run_remote_external_mailbox_watch_loop(
        &host,
        RemoteMailboxWatchTarget {
            peer_host: "peer-post-shutdown",
            peer_id: &reg2.peer_id,
            remote_thread: &thread,
            remote_input: &input,
            after_seq: 0,
            cfg: RemoteMailboxWatchConfig {
                max_total: Duration::from_secs(2),
                needs_human_initial_backoff: Duration::from_millis(50),
                needs_human_max_backoff: Duration::from_millis(100),
            },
        },
        move |_cursor| {
            let c = post_shutdown_ref.clone();
            async move {
                c.fetch_add(1, Ordering::SeqCst);
                SurfaceResult::ok(json!({ "outcome": "needs_human" }))
            }
        },
    )
    .await;
    assert_eq!(post_shutdown_calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn p1_5b_watch_for_external_mailbox_dedups_and_releases_on_shutdown() {
    use crate::engine::fake::{FakeEngine, FakeScript};
    use goat2_contracts::{InputId, RuntimeMode};
    use std::time::Duration;

    let dir = tempfile::tempdir().unwrap();
    let store: Arc<dyn ThreadStore> = Arc::new(LaneAStore::open(dir.path()).expect("open store").0);
    let opts = HostOptions::new(
        dir.path().to_path_buf(),
        1,
        "ui-token".into(),
        dir.path().display().to_string(),
    );
    let fake = Arc::new(FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    }));
    let stall = StallRecorder::open(dir.path()).unwrap();
    let host = Host::open(opts, store, fake, stall).unwrap();

    let thread = create_thread(
        &host,
        None,
        NewThread {
            project_id: None,
            kind: ThreadKind::User,
            side_chat_of: None,
            title: "Dedup Watch".into(),
            bot_id: None,
            parent: None,
            launched_by: None,
            engine: EngineConfig {
                additional_workspace_roots: None,
                interaction_mode: None,
                provider_instance_id: "codex".into(),
                model_selection: goat2_contracts::ModelSelection {
                    instance_id: "codex".into(),
                    model: "gpt-test".into(),
                    options: None,
                },
                runtime_mode: RuntimeMode::FullAccess,
                cwd: dir.path().display().to_string(),
            },
            bot_work_kind: None,
        },
    )
    .unwrap();

    let now = crate::core::external_mailbox::now_unix_ms();
    let reg = host
        .mcp_state()
        .external_mailboxes()
        .register("tok_dedup_w", Some("dedup"), None, Some(3600), now)
        .unwrap();
    let input = InputId::new("in_dedup_1");

    let tasks_before = host.mcp().tracked_tasks();
    host.mcp()
        .watch_for_external_mailbox(reg.peer_id.clone(), thread.id.clone(), input.clone(), 0);
    assert_eq!(host.mcp().tracked_tasks(), tasks_before + 1);
    assert_eq!(
        host.mcp_state().external_mailboxes().active_watcher_count(),
        1
    );

    // Duplicate call for identical (peer_id, "local", thread, input) MUST NOT spawn a 2nd task!
    host.mcp()
        .watch_for_external_mailbox(reg.peer_id.clone(), thread.id.clone(), input.clone(), 0);
    assert_eq!(host.mcp().tracked_tasks(), tasks_before + 1);
    assert_eq!(
        host.mcp_state().external_mailboxes().active_watcher_count(),
        1
    );

    host.shutdown().await;
    // Wait briefly for aborted task to unwind and drop MailboxWatcherGuard.
    for _ in 0..40 {
        if host.mcp_state().external_mailboxes().active_watcher_count() == 0 {
            break;
        }
        // discipline-allow: test-fixed-sleep moved unchanged from core/mcp_ops.rs
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(
        host.mcp_state().external_mailboxes().active_watcher_count(),
        0
    );
}

#[tokio::test]
async fn display_parent_rejects_unavailable_destination_before_mutation() {
    let (_dir, host, id, caller) = make_host();
    let before = host.store().card(&id).unwrap();
    let args = serde_json::from_value(
        json!({"action":"reparent","parentThreadId":"missing","clientRequestId":"missing-target"}),
    )
    .unwrap();
    let result = host.mcp().thread_organize(&caller, args).await;
    assert!(matches!(result, SurfaceResult::Error { .. }), "{result:?}");
    assert_eq!(host.store().card(&id).unwrap(), before);
    host.shutdown().await;
}

#[tokio::test]
async fn display_parent_uses_launch_ownership_and_checks_both_runtime_modes() {
    let (dir, host, id, caller) = make_host();
    let target = make_top_level(&host, &dir, "Readable destination", None);
    let launched = host
        .mcp()
        .thread_launch(
            &caller,
            serde_json::from_value(json!({
                "title":"Local launch", "cwd":dir.path(), "clientRequestId":"launch"
            }))
            .unwrap(),
        )
        .await;
    let SurfaceResult::Ok { value, .. } = launched else {
        panic!("launch failed: {launched:?}");
    };
    let source = ThreadId::new(value["threadId"].as_str().unwrap());
    let before = host.store().card(&source).unwrap();
    let args = serde_json::from_value(json!({
        "threadId":source, "action":"reparent", "parentThreadId":target, "clientRequestId":"move"
    }))
    .unwrap();
    host.mcp()
        .authorize_thread_organize(&caller, &args)
        .await
        .unwrap();
    let moved = host.mcp().thread_organize(&caller, args.clone()).await;
    assert!(matches!(moved, SurfaceResult::Ok { .. }), "{moved:?}");
    let card = host.store().card(&source).unwrap();
    assert_eq!(card.organized_parent_thread_id, Some(Some(target.clone())));
    assert_eq!(card.launched_by, before.launched_by);
    assert!(!host.is_owned_child_or_launch(&target, &card));
    assert!(host.is_owned_child_or_launch(&id, &card));
    let foreign = serde_json::from_value(json!({
        "threadId":target, "action":"unparent", "clientRequestId":"foreign"
    }))
    .unwrap();
    assert_eq!(
        host.mcp()
            .authorize_thread_organize(&caller, &foreign)
            .await
            .unwrap_err()
            .reason,
        "not_your_child"
    );

    let set_mode = |thread: &ThreadId, mode| {
        host.append(
            thread,
            vec![LogEvent::ThreadChanged(Box::new(
                goat2_contracts::ThreadChanged {
                    runtime_mode: Some(mode),
                    ..Default::default()
                },
            ))],
        )
        .unwrap();
    };
    for endpoint in [&target, &source] {
        set_mode(endpoint, RuntimeMode::FullAccess);
        let before = host.store().card(&source).unwrap();
        let denied = host
            .mcp()
            .authorize_thread_organize(&caller, &args)
            .await
            .unwrap_err();
        assert_eq!(denied.reason, "runtime_mode_escalation_denied");
        let result = host.mcp().thread_organize(&caller, args.clone()).await;
        assert_eq!(
            result.error().unwrap().reason,
            "runtime_mode_escalation_denied"
        );
        assert_eq!(host.store().card(&source).unwrap(), before);
        set_mode(endpoint, RuntimeMode::Auto);
    }
    host.runtime_update(&id, |rt| rt.active_run = None);
    let unparent = serde_json::from_value(json!({
        "threadId":source, "action":"unparent", "clientRequestId":"ended"
    }))
    .unwrap();
    let stale = host.mcp().thread_organize(&caller, unparent).await;
    assert_eq!(stale.error().unwrap().reason, "no_active_run");
    assert_eq!(
        host.store()
            .card(&source)
            .unwrap()
            .organized_parent_thread_id,
        Some(Some(target))
    );
    host.shutdown().await;
}

#[tokio::test]
async fn display_parent_requires_cross_thread_read_permission_for_the_destination() {
    let (dir, host, id, caller) = make_host();
    let target = make_top_level(&host, &dir, "Other thread", None);
    register_bot_fixture(&host, &id);
    host.bot_state()
        .lock_bots()
        .unwrap()
        .last_mut()
        .unwrap()
        .capabilities = Some(goat2_contracts::BotSessionCapabilities::NO_PERSONAL_CAPABILITIES);
    let input = serde_json::from_value(json!({
        "action":"reparent","parentThreadId":target,"clientRequestId":"restricted"
    }))
    .unwrap();
    let denied = host
        .mcp()
        .authorize_thread_organize(&caller, &input)
        .await
        .unwrap_err();
    assert_eq!(denied.reason, "capability_denied");
    let result = host.mcp().thread_organize(&caller, input).await;
    assert_eq!(result.error().unwrap().reason, "capability_denied");
    assert_eq!(
        host.store().card(&id).unwrap().organized_parent_thread_id,
        None
    );
    host.shutdown().await;
}

#[tokio::test]
async fn thread_list_client_request_id_reconciles_launch_and_start_read_only_and_isolates_callers()
{
    let (dir, host, _parent_id, caller_a) = make_host();
    let other_id = make_top_level(&host, &dir, "Other caller", None);
    let caller_b = Caller {
        thread_id: other_id,
        run_id: RunId::new("run-other"),
        process_generation: 1,
        kind: ThreadKind::User,
    };

    let ok_val = |res: SurfaceResult| -> serde_json::Value {
        match res {
            SurfaceResult::Ok { value, .. } => value,
            other => panic!("expected SurfaceResult::Ok, got {other:?}"),
        }
    };

    // 1. Start a child worker with clientRequestId via thread.start.
    let start_args: crate::api::ThreadStartMcpInput = serde_json::from_value(json!({
        "task": "Reconcile me via clientRequestId",
        "title": "Started Worker",
        "mode": "async",
        "clientRequestId": "start-key-42"
    }))
    .unwrap();
    let started = ok_val(host.mcp().thread_start(&caller_a, start_args).await);
    let started_id = started["started"]["childThreadId"]
        .as_str()
        .unwrap_or_else(|| panic!("expected started.childThreadId in {started}"))
        .to_owned();

    // 2. Launch a sibling thread with clientRequestId via thread.launch.
    let launch_args: ThreadLaunchArgs = serde_json::from_value(json!({
        "title": "Launched Thread",
        "cwd": dir.path(),
        "clientRequestId": "launch-key-99"
    }))
    .unwrap();
    let launched = ok_val(host.mcp().thread_launch(&caller_a, launch_args).await);
    let launched_id = launched["threadId"]
        .as_str()
        .expect("launched threadId")
        .to_owned();

    let card_count_before = host.store().cards().len();

    // 3. Reconcile both via thread.list(clientRequestId) + verify contracts-rs schema parity.
    for (key, expected_id) in [
        ("start-key-42", &started_id),
        ("launch-key-99", &launched_id),
    ] {
        let payload = json!({ "clientRequestId": key });
        let contract_input: goat2_contracts::ThreadListMcpInput =
            serde_json::from_value(payload.clone()).expect("contracts-rs ThreadListMcpInput");
        assert_eq!(contract_input.client_request_id.as_deref(), Some(key));
        let args: ThreadListArgs = serde_json::from_value(payload).expect("ThreadListArgs");

        let res = ok_val(host.mcp().thread_list(&caller_a, args).await);
        assert_eq!(res["total"], 1, "{res}");
        assert_eq!(res["totalAllProjects"], 1, "{res}");
        assert!(res.get("hint").is_none(), "no unrelated count hint: {res}");
        let threads = res["threads"].as_array().unwrap();
        assert_eq!(threads.len(), 1);
        assert_eq!(threads[0]["threadId"], expected_id.as_str());
    }

    // 4. Unknown clientRequestId returns empty and performs ZERO writes.
    let unknown = ok_val(
        host.mcp()
            .thread_list(
                &caller_a,
                ThreadListArgs {
                    client_request_id: Some("never-sent-key".into()),
                    ..ThreadListArgs::default()
                },
            )
            .await,
    );
    assert_eq!(unknown["total"], 0);
    assert_eq!(unknown["threads"].as_array().unwrap().len(), 0);
    assert_eq!(
        host.store().cards().len(),
        card_count_before,
        "read-only thread.list must not create or mutate threads"
    );

    // 5. Cross-caller isolation: caller B cannot see caller A's clientRequestId keys.
    for key in ["start-key-42", "launch-key-99"] {
        let isolated = ok_val(
            host.mcp()
                .thread_list(
                    &caller_b,
                    ThreadListArgs {
                        client_request_id: Some(key.into()),
                        all_projects: Some(true),
                        ..ThreadListArgs::default()
                    },
                )
                .await,
        );
        assert_eq!(
            isolated["total"], 0,
            "caller B must not observe caller A key {key}: {isolated}"
        );
    }

    // 6. Invalid clientRequestId tokens fail closed with invalid_params.
    for bad in ["", "   ", "bad\nkey"] {
        let err = host
            .mcp()
            .thread_list(
                &caller_a,
                ThreadListArgs {
                    client_request_id: Some(bad.into()),
                    ..ThreadListArgs::default()
                },
            )
            .await;
        assert_eq!(err.error().unwrap().reason, "invalid_params", "{bad:?}");
    }

    host.shutdown().await;
}
