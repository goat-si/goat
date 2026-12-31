use super::*;
use crate::bot::runtime::Stall;
use crate::core::commands::{NewThread, ask, create_thread, engine_config};
use crate::core::test_hosts::{make_host_with, selection, start_solo_hub};
use crate::engine::fake::FakeScript;

async fn stalled_send(stall: Stall, seconds: u64) -> Refusal {
    use tokio::time::{Duration, timeout};
    let (host, _dir, _) = make_host_with(|_| {}, FakeScript::default()).await;
    let bot = host
        .bot(&goat2_contracts::BotId::new("goat"))
        .unwrap()
        .session_thread_id;
    host.bot_admission().stall.set(stall).unwrap();
    let send = send(&host, &bot, "test");
    tokio::pin!(send);
    // Wait for the exact blocking point before advancing virtual time.
    // Engine setup includes disk work outside the paused runtime.
    let ready = host.bot_admission().stalled.notified();
    tokio::select! {
        _ = &mut send => panic!("send completed before reaching the stall"),
        result = timeout(Duration::from_secs(10), ready) => result.expect("stall not reached"),
    }
    tokio::time::pause();
    let result = timeout(Duration::from_secs(seconds), send).await;
    tokio::time::resume();
    let refusal = result
        .expect("bot send still waiting")
        .expect_err("premature success");
    host.shutdown().await;
    refusal
}

#[tokio::test]
async fn admission_6212_times_out_before_mutation() {
    let err = stalled_send(Stall::Admission, 35).await;
    assert_eq!(err.code, Reason::BrainFenced);
    assert!(err.message.contains("Hub write admission timed out"));
}

#[tokio::test]
async fn finish_6212_times_out_with_uncertain_delivery() {
    let err = stalled_send(Stall::Finish, 70).await;
    assert_eq!(err.code, Reason::UnknownOutcome);
    assert!(err.message.contains("replication timed out"));
}

#[tokio::test]
async fn a_person_reads_why_the_hub_refused() {
    use goat2_host_ports::bot::brain_fence::{HUB_LOCKED, HubNow};
    let (host, dir, _) = make_host_with(|_| {}, FakeScript::default()).await;
    let bot = host
        .bot(&goat2_contracts::BotId::new("goat"))
        .unwrap()
        .session_thread_id;
    let say = async || {
        let owner = UiSend {
            expected_pool_owner: None,
        };
        ask(&host, &bot, |reply| {
            Msg::UiInput(input("hello"), reply, owner, None)
        })
        .await
    };
    host.bot_admission().freeze(dir.path()).unwrap();
    let locked = say().await.unwrap_err();
    assert_eq!(locked.code, Reason::BrainFenced);
    assert_eq!(locked.message, HUB_LOCKED);
    host.bot_admission().thaw(dir.path()).unwrap();
    assert_eq!(host.hub_now(), HubNow::Ready);
    say().await.expect("open again");
    host.shutdown().await;
}

fn input(text: &str) -> NewInput {
    NewInput {
        from: InputSource::User,
        mode: Some(InputMode::Followup),
        ..NewInput::system(text.to_owned(), text.to_owned())
    }
}

async fn send(host: &Host, thread: &ThreadId, text: &str) -> Result<InputAck, Refusal> {
    ask(host, thread, |reply| Msg::Input(input(text), reply)).await
}

#[tokio::test]
async fn scheduled_6212_long_turn_records_one_input() {
    use tokio::time::{Duration, timeout};
    let (host, _dir, fake) = make_host_with(
        |_| {},
        FakeScript {
            auto_finish: false,
            ..Default::default()
        },
    )
    .await;
    let bot = host
        .bot(&goat2_contracts::BotId::new("goat"))
        .unwrap()
        .session_thread_id;
    host.bot_admission().stall.set(Stall::Receipt).unwrap();
    let mut fire = input("firing");
    fire.from = InputSource::System;
    let send = ask(&host, &bot, |reply| Msg::Input(fire, reply));
    tokio::pin!(send);
    tokio::select! {
        result = &mut send => panic!("premature receipt: {result:?}"),
        result = timeout(Duration::from_secs(10), async {
            while fake.active_turn(&bot).is_none() {
                tokio::task::yield_now().await;
            }
        }) => result.expect("scheduled turn did not start"),
    }
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(180)).await;
    tokio::select! {
        biased;
        result = &mut send => panic!("scheduled turn timed out: {result:?}"),
        _ = tokio::task::yield_now() => {}
    }
    tokio::time::resume();
    assert!(fake.finish_turn(&bot, "done"));
    let ack = timeout(Duration::from_secs(10), send)
        .await
        .unwrap()
        .unwrap();
    let accepted = host
        .store()
        .read_after(&bot, 0)
        .unwrap()
        .into_iter()
        .filter_map(|line| match line.event {
            LogEvent::InputAccepted(input) if input.client_request_id == "firing" => {
                Some(input.input_id)
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(accepted, [ack.input_id]);
    assert_eq!(fake.turn_inputs(&bot).len(), 1);
    host.shutdown().await;
}

#[derive(Clone, Copy, PartialEq)]
enum Sender {
    Ui,
    Run,
    Mcp,
}

async fn delayed_answer(sender: Sender) {
    use crate::core::commands::CallerRun;
    use tokio::time::{Duration, timeout};
    let (host, _dir, _) = make_host_with(|_| {}, FakeScript::default()).await;
    let bot = host
        .bot(&goat2_contracts::BotId::new("goat"))
        .unwrap()
        .session_thread_id;
    let (tx, mut mailbox) = mpsc::unbounded_channel();
    host.inner.actors.lock().unwrap().insert(bot.clone(), tx);
    let send = ask(&host, &bot, |reply| {
        let mut msg = input("delayed");
        match sender {
            Sender::Ui => Msg::UiInput(
                msg,
                reply,
                UiSend {
                    expected_pool_owner: None,
                },
                None,
            ),
            Sender::Run => {
                msg.caller_run = Some(CallerRun {
                    thread_id: ThreadId::new("caller"),
                    run_id: RunId::new("run"),
                    process_generation: 1,
                });
                Msg::Input(msg, reply)
            }
            // The production MCP thread.send shape (mcp_ops/thread_send.rs).
            Sender::Mcp => {
                msg.creation_source = Some(goat2_contracts::CreationSource::Mcp);
                Msg::InputWithCeiling(msg, goat2_contracts::RuntimeMode::FullAccess, reply)
            }
        }
    });
    tokio::pin!(send);
    let msg = tokio::select! {
        result = &mut send => panic!("premature result: {result:?}"),
        msg = mailbox.recv() => msg.unwrap()
    };
    tokio::time::pause();
    assert!(
        timeout(Duration::from_secs(180), &mut send).await.is_err(),
        "timed out before actor acceptance"
    );
    let (reply, _receipt) = match msg {
        Msg::UiInput(_, reply, ..) => (reply, None),
        Msg::BotReceipt(receipt, _, msg) => match *msg {
            Msg::Input(_, reply) | Msg::InputWithCeiling(_, _, reply) => (reply, Some(receipt)),
            _ => panic!("wrong message"),
        },
        _ => panic!("wrong envelope"),
    };
    reply
        .send(Ok(InputAck {
            input_id: InputId::new("accepted"),
            run_id: None,
            repeated: false,
        }))
        .unwrap();
    let result = timeout(Duration::from_secs(125), send)
        .await
        .expect("bot send still waiting");
    tokio::time::resume();
    if sender == Sender::Ui {
        result.unwrap();
    } else {
        let err = result.unwrap_err();
        assert_eq!(err.code, Reason::UnknownOutcome);
        assert!(
            err.message.contains("accepted")
                && err.message.contains("read the thread before resending")
        );
        // thread.send reports it as an unknown outcome, never as unsendable.
        match crate::core::peer_exec::thread_send_refusal(err) {
            crate::api::SurfaceResult::Error { error } => {
                assert_eq!(error.reason, "unknown_outcome")
            }
            _ => panic!("refusal mapped to success"),
        }
    }
    host.inner.actors.lock().unwrap().remove(&bot);
    host.shutdown().await;
}

#[tokio::test]
async fn receipt_6212_never_arrives() {
    delayed_answer(Sender::Run).await;
}

#[tokio::test]
async fn mcp_receipt_6212_never_arrives() {
    delayed_answer(Sender::Mcp).await;
}

#[tokio::test]
async fn ui_6212_waits_for_actor_acceptance() {
    delayed_answer(Sender::Ui).await;
}

#[tokio::test]
async fn ui_send_ack_does_not_wait_for_protected_turn_completion() {
    use crate::api::WsHost;
    use crate::send_trace::{ACTIVE, SendTrace};
    use tokio::time::{Duration, timeout};

    let (host, _dir, fake) = make_host_with(
        |_| {},
        FakeScript {
            auto_finish: false,
            ..Default::default()
        },
    )
    .await;
    fake.without_steering();
    let bot = host
        .bot(&goat2_contracts::BotId::new("goat"))
        .unwrap()
        .session_thread_id;
    let mut write = BotWrite::admit(&host).unwrap();
    write.protect(());
    write
        .scope(&host, send(&host, &bot, "start"))
        .await
        .unwrap();
    timeout(Duration::from_secs(10), async {
        while fake.active_turn(&bot).is_none() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();

    let followup = serde_json::from_value(serde_json::json!({
        "type":"send_input", "reqId":"second", "clientRequestId":"followup",
        "threadId":bot, "text":"next", "mode":"followup"
    }))
    .unwrap();
    let live = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
    let ack = timeout(
        Duration::from_secs(3),
        ACTIVE.scope(
            SendTrace::new("second".into()).unwrap(),
            host.command_from_connection(1, live, followup),
        ),
    )
    .await;
    let entries =
        host.inner
            .diagnostics
            .as_ref()
            .unwrap()
            .host_log()
            .recent(1, None, Some("send_path"));
    let fields = entries[0].fields.as_ref().unwrap();
    assert_eq!(fields["queuedReason"], "run_active");
    assert!(!fields.to_string().contains("next"));
    let queue = host.store().fold(&bot).unwrap().queued_inputs;
    assert!(fake.active_turn(&bot).is_some());
    assert!(fake.finish_turn(&bot, "done"));
    drop(write);
    host.shutdown().await;
    assert_eq!(queue.len(), 1);
    assert_eq!(
        ack.expect("local acceptance waited for the active turn")
            .unwrap()
            .input_id,
        Some(queue[0].input_id.clone())
    );
}

/// #7998: on a Hub-managed host the reply to a bot's retry waits for the retried turn. Other
/// commands, a repeated retry and Stop must still be answered while that turn runs.
#[tokio::test]
async fn hub_bot_retry_keeps_other_commands_answering_until_its_turn_ends() {
    use crate::api::WsHost;
    use tokio::time::{Duration, timeout};

    let script = FakeScript {
        auto_finish: false,
        ..Default::default()
    };
    let (host, dir, fake) = make_host_with(|_| {}, script).await;
    let bot = host
        .bot(&goat2_contracts::BotId::new("goat"))
        .unwrap()
        .session_thread_id;
    let cp = start_solo_hub(&host, dir.path()).await;
    assert!(host.hub_managed());
    // Every bot write is protected, and its receipt succeeds once the turn has ended.
    host.bot_admission().stall.set(Stall::Receipt).unwrap();
    let wait_turn = async || {
        timeout(Duration::from_secs(10), async {
            while fake.active_turn(&bot).is_none() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("turn did not start");
        fake.active_turn(&bot).unwrap()
    };
    let command = |kind: &str, key: &str| {
        let mut frame = serde_json::json!({"type":kind, "reqId":key, "clientRequestId":key});
        if kind != "list_scheduled_tasks" {
            frame["threadId"] = serde_json::json!(bot);
        }
        let (host, frame) = (host.clone(), serde_json::from_value(frame).unwrap());
        tokio::spawn(async move { host.command(frame).await })
    };
    let answer = async |what: &str, task: tokio::task::JoinHandle<crate::api::CommandReply>| {
        let reply = timeout(Duration::from_secs(5), task).await;
        let holder = host.inner.command_lock.holder();
        reply
            .unwrap_or_else(|_| panic!("{what} got no answer; command lock holder: {holder:?}"))
            .unwrap()
    };

    let first = send(&host, &bot, "start");
    let limit = async {
        let turn_id = wait_turn().await;
        let limited = EngineEvent::UsageLimited {
            turn_id: Some(turn_id.clone()),
            message: "limit".into(),
            reset_at: None,
        };
        let outcome = TurnOutcome::Failed {
            reason: "limit".into(),
        };
        assert!(fake.emit(&bot, limited));
        assert!(fake.emit(&bot, EngineEvent::TurnFinished { turn_id, outcome }));
    };
    let (first, ()) = timeout(Duration::from_secs(20), async {
        tokio::join!(first, limit)
    })
    .await
    .expect("limited turn did not end");
    first.unwrap();

    let retried = command("retry_thread", "retry");
    wait_turn().await;
    let list = command("list_scheduled_tasks", "list");
    answer("list_scheduled_tasks", list).await.unwrap();

    // The same request joins the first one. A new one is refused, and neither starts a turn.
    let repeated = command("retry_thread", "retry");
    let again = command("retry_thread", "retry-again");
    let refused = answer("a second retry", again).await.unwrap_err();
    assert_eq!(refused.reason, "not_allowed");
    assert!(!retried.is_finished() && !repeated.is_finished());

    let stop = command("stop_thread", "stop");
    answer("stop_thread", stop).await.unwrap();
    assert!(fake.active_turn(&bot).is_none());
    assert_eq!(answer("retry", retried).await.unwrap().deduped, None);
    let repeated = answer("the repeated retry", repeated).await.unwrap();
    assert_eq!(repeated.deduped, Some(true));
    assert_eq!(fake.turn_inputs(&bot).len(), 2);
    host.shutdown().await;
    cp.shutdown().await;
}

#[tokio::test]
async fn idle_bot_ws_sends_start_without_queue_reason() {
    use crate::api::WsHost;
    use crate::send_trace::{ACTIVE, SendTrace};
    use tokio::time::{Duration, timeout};

    let (host, _dir, fake) = make_host_with(
        |_| {},
        FakeScript {
            auto_finish: false,
            ..Default::default()
        },
    )
    .await;
    let thread = host
        .bot(&goat2_contracts::BotId::new("goat"))
        .unwrap()
        .session_thread_id;
    send(&host, &thread, "first").await.unwrap();
    for mode in ["steer", "followup"] {
        timeout(Duration::from_secs(10), async {
            while fake.active_turn(&thread).is_none() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert!(fake.finish_turn(&thread, "done"));
        timeout(Duration::from_secs(10), async {
            while host.store().fold(&thread).unwrap().active_run_id.is_some() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        let frame = serde_json::from_value(serde_json::json!({
            "type":"send_input", "reqId":mode, "clientRequestId":mode,
            "threadId":thread, "text":"private payload", "mode":mode
        }))
        .unwrap();
        let live = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
        ACTIVE
            .scope(
                SendTrace::new(mode.into()).unwrap(),
                host.command_from_connection(1, live, frame),
            )
            .await
            .unwrap();
        let lines = host.store().read_after(&thread, 0).unwrap();
        assert!(
            lines.iter().any(|line| matches!(&line.event,
            LogEvent::InputAccepted(input) if input.client_request_id == mode && input.starts_run))
        );
        let entries =
            host.inner
                .diagnostics
                .as_ref()
                .unwrap()
                .host_log()
                .recent(1, None, Some("send_path"));
        let fields = entries[0].fields.as_ref().unwrap();
        assert!(fields.get("queuedReason").is_none());
        assert!(
            !fields["stages"]
                .as_array()
                .unwrap()
                .iter()
                .any(|s| s[0] == "command_rejected")
        );
    }
    timeout(Duration::from_secs(10), async {
        while fake.active_turn(&thread).is_none() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert!(fake.finish_turn(&thread, "done"));
    host.shutdown().await;
}

#[tokio::test]
async fn rejected_bot_input_reports_admission_on_desktop_and_phone() {
    use crate::api::WsHost;
    use crate::send_trace::{ACTIVE, SendTrace};
    let (host, dir, _) = make_host_with(|_| {}, FakeScript::default()).await;
    let thread = host
        .bot(&goat2_contracts::BotId::new("goat"))
        .unwrap()
        .session_thread_id;
    host.bot_admission().freeze(dir.path()).unwrap();
    for phone in [false, true] {
        let key = format!("test-{phone}");
        let frame = serde_json::from_value(serde_json::json!({
            "type":"send_input", "reqId":key, "clientRequestId":key,
            "threadId":thread, "text":"private payload", "mode":"followup"
        }))
        .unwrap();
        let live = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
        let error = ACTIVE
            .scope(SendTrace::new(key).unwrap(), async {
                if phone {
                    host.command_from_phone_connection(1, live, frame).await
                } else {
                    host.command_from_connection(1, live, frame).await
                }
            })
            .await
            .unwrap_err();
        assert_eq!(error.reason, "brain_fenced");
        let entries =
            host.inner
                .diagnostics
                .as_ref()
                .unwrap()
                .host_log()
                .recent(1, None, Some("send_path"));
        let fields = entries[0].fields.as_ref().unwrap();
        assert_eq!(fields["rejectCode"], "failed_precondition");
        assert_eq!(fields["rejectReason"], "brain_fenced");
        let stages = fields["stages"].as_array().unwrap();
        assert!(stages.iter().any(|s| s[0] == "mailbox_dequeue"));
        assert!(stages.iter().any(|s| s[0] == "command_rejected"));
        assert!(!fields.to_string().contains("private payload"));
    }
    assert!(host.store().fold(&thread).unwrap().queued_inputs.is_empty());
    host.shutdown().await;
}

#[tokio::test]
async fn immediate_permit_reuses_protected_turn_write() {
    let (host, _dir, _) = make_host_with(|_| {}, FakeScript::default()).await;
    let thread = host
        .bot(&goat2_contracts::BotId::new("goat"))
        .unwrap()
        .session_thread_id;
    let (tx, _rx) = mpsc::unbounded_channel();
    let (mut actor, _) =
        super::super::spawn::new_actor(host.clone(), host.store().card(&thread).unwrap(), tx);
    let permit = host
        .inner
        .sched
        .acquire_for(Priority::Human, thread)
        .await
        .unwrap();
    actor.phase = Phase::WaitingPermit;
    actor.start_admitted = true;
    let mut turn = BotWrite::admit(&host).unwrap();
    turn.protect(());
    let mut writes = Writes {
        turn: Some(turn),
        receipts: vec![],
    };
    let (_, entry) = writes
        .enter(&mut actor, Msg::Permit(permit), false)
        .await
        .unwrap();
    assert!(
        entry.write.unwrap().protected(),
        "permit must reuse protected turn write"
    );
    drop(writes);
    drop(actor);
    host.shutdown().await;
}

#[tokio::test]
async fn idle_check_starts_stranded_queue_and_respects_holds() {
    use tokio::time::{Duration, timeout};
    let (host, dir, fake) = make_host_with(
        |opts| opts.actor_idle_retention = Some(Duration::from_millis(100)),
        FakeScript {
            auto_finish: false,
            ..Default::default()
        },
    )
    .await;
    let thread = host
        .bot(&goat2_contracts::BotId::new("goat"))
        .unwrap()
        .session_thread_id;
    let input = goat2_contracts::InputAccepted {
        input_id: InputId::new("stranded-idle"),
        from: InputSource::User,
        mode: InputMode::Followup,
        text: "hello".into(),
        attachments: vec![],
        context_records: vec![],
        client_request_id: "stranded-idle".into(),
        created_by: None,
        sender_thread_id: None,
        creation_source: None,
        kind: None,
        source: None,
        request_hash: None,
        starts_run: false,
        model_override: None,
        quoted_message: None,
        trigger: None,
    };
    host.append(&thread, vec![LogEvent::InputAccepted(input)])
        .unwrap();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (mut actor, _) =
        super::super::spawn::new_actor(host.clone(), host.store().card(&thread).unwrap(), tx);
    actor
        .handle(Msg::IdleCheck(actor.idle_gen.wrapping_add(1)))
        .await;
    assert!(matches!(actor.phase, Phase::Idle));
    actor.held = true;
    actor.handle(Msg::IdleCheck(actor.idle_gen)).await;
    assert!(matches!(actor.phase, Phase::Idle));
    assert!(rx.try_recv().is_err());
    actor.held = false;
    let request: goat2_contracts::RequestOpened = serde_json::from_value(serde_json::json!({
        "requestId": "waiting", "runId": null, "itemId": null,
        "kind": "approval", "summary": "approve"
    }))
    .unwrap();
    host.append(&thread, vec![LogEvent::RequestOpened(request)])
        .unwrap();
    actor.handle(Msg::IdleCheck(actor.idle_gen)).await;
    assert!(matches!(actor.phase, Phase::Idle));
    assert!(rx.try_recv().is_err());
    host.append(
        &thread,
        vec![LogEvent::RequestResolved(
            goat2_contracts::RequestResolved {
                request_id: goat2_contracts::RequestId::new("waiting"),
                outcome: goat2_contracts::RequestOutcome::Cancel,
                option_id: None,
                text: None,
                answers: None,
            },
        )],
    )
    .unwrap();
    actor.handle(Msg::IdleCheck(actor.idle_gen)).await;
    assert!(matches!(actor.phase, Phase::WaitingPermit));
    assert!(matches!(rx.try_recv(), Ok(Msg::Permit(_))));
    for _ in 1..3 {
        actor.phase = Phase::Idle;
        actor.handle(Msg::IdleCheck(actor.idle_gen)).await;
        assert!(matches!(actor.phase, Phase::WaitingPermit));
        assert!(matches!(rx.try_recv(), Ok(Msg::Permit(_))));
    }
    actor.phase = Phase::Idle;
    let generation = actor.idle_gen;
    actor.handle(Msg::IdleCheck(actor.idle_gen)).await;
    assert!(matches!(actor.phase, Phase::Idle));
    assert!(rx.try_recv().is_err());
    assert_ne!(
        actor.idle_gen, generation,
        "stranded head must keep an idle timer"
    );
    // Set the three attempts in the past to exercise the next deadline without sleeping.
    actor.stranded = Default::default();
    let past = std::time::Instant::now() - Duration::from_secs(61);
    assert!(actor.stranded.due(host.store().fold(&thread), false, past));
    for _ in 0..3 {
        actor.stranded.attempted(thread.as_str(), past);
    }
    actor.handle(Msg::IdleCheck(actor.idle_gen)).await;
    assert!(matches!(actor.phase, Phase::WaitingPermit));
    assert!(matches!(rx.try_recv(), Ok(Msg::Permit(_))));
    actor.phase = Phase::Idle;
    // Admission can reject the timer itself, before handle runs.
    host.bot_admission().freeze(dir.path()).unwrap();
    actor.stranded = Default::default();
    let mut writes = Writes::default();
    for n in 0..3 {
        let generation = actor.idle_gen;
        assert!(
            writes
                .enter(&mut actor, Msg::IdleCheck(generation), false)
                .await
                .is_none()
        );
        assert_ne!(actor.idle_gen, generation, "attempt {n} must rearm");
    }
    let generation = actor.idle_gen;
    let (msg, entry) = writes
        .enter(&mut actor, Msg::IdleCheck(generation), false)
        .await
        .expect("backoff idle check stays read-only");
    assert!(entry.read_only);
    actor.idle_read_only = entry.read_only;
    actor.handle(msg).await;
    assert_ne!(actor.idle_gen, generation, "backoff attempt must rearm");
    host.bot_admission().thaw(dir.path()).unwrap();
    drop(actor);
    // A fresh mailbox with only its real idle timer starts the same durable input.
    let _mailbox = host.actor(&thread).unwrap();
    timeout(Duration::from_secs(10), async {
        while fake.active_turn(&thread).is_none() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert!(fake.finish_turn(&thread, "done"));
    host.shutdown().await;
}

#[tokio::test]
async fn refused_immediate_permit_releases_the_retained_guard_and_receipt() {
    let (host, dir, _) = make_host_with(|_| {}, FakeScript::default()).await;
    let thread = host
        .bot(&goat2_contracts::BotId::new("goat"))
        .unwrap()
        .session_thread_id;
    let (tx, _rx) = mpsc::unbounded_channel();
    let (mut actor, _) =
        super::super::spawn::new_actor(host.clone(), host.store().card(&thread).unwrap(), tx);
    let permit = host
        .inner
        .sched
        .acquire_for(Priority::Human, thread)
        .await
        .unwrap();
    actor.phase = Phase::WaitingPermit;
    actor.start_admitted = true;
    let (done, mut result) = oneshot::channel();
    let mut writes = Writes::default();
    let mut write = BotWrite::admit(&host).unwrap();
    write.protect(());
    writes
        .leave(
            &actor,
            Message {
                write: Some(write),
                borrowed: false,
                caller_waits_in_turn: false,
                receipt: Some(done),
                read_only: false,
            },
        )
        .await;
    assert!(host.bot_admission().freeze(dir.path()).is_err());
    assert!(
        writes
            .enter(&mut actor, Msg::Permit(permit), false)
            .await
            .is_none()
    );
    assert!(matches!(actor.phase, Phase::Idle));
    assert!(
        host.bot_admission().freeze(dir.path()).is_ok(),
        "refused permit retained the ticket"
    );
    assert!(result.try_recv().unwrap().is_err());
    drop(actor);
    host.shutdown().await;
}

#[tokio::test]
async fn freeze_drains_active_turn_and_preserves_queue_without_stopping_user_threads() {
    let (host, dir, fake) = make_host_with(
        |_| {},
        FakeScript {
            auto_finish: false,
            ..Default::default()
        },
    )
    .await;
    // Human followups steer on capable engines. Force a real queued write.
    fake.without_steering();
    let bot = host
        .bot(&goat2_contracts::BotId::new("goat"))
        .unwrap()
        .session_thread_id;
    let user = create_thread(
        &host,
        None,
        NewThread {
            kind: ThreadKind::User,
            bot_work_kind: None,
            title: "user".into(),
            bot_id: None,
            parent: None,
            launched_by: None,
            side_chat_of: None,
            project_id: None,
            engine: engine_config(
                &selection(),
                goat2_contracts::RuntimeMode::FullAccess,
                host.options().default_cwd.clone(),
            ),
        },
    )
    .unwrap()
    .id;
    send(&host, &bot, "active").await.unwrap();
    let wait_turn = async |id: &ThreadId| {
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            while fake.active_turn(id).is_none() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
    };
    wait_turn(&bot).await;
    let queued = send(&host, &bot, "queued").await.unwrap();
    assert!(
        host.store()
            .fold(&bot)
            .unwrap()
            .queued_inputs
            .iter()
            .any(|q| q.input_id == queued.input_id)
    );
    let gate = host.bot_admission();
    assert!(gate.freeze(dir.path()).is_err());
    assert_eq!(
        send(&host, &bot, "blocked").await.unwrap_err().code,
        Reason::BrainFenced
    );
    let edit = QueueEdit::Cancel {
        input_id: queued.input_id.clone(),
        expected_queue_revision: None,
    };
    assert_eq!(
        ask(&host, &bot, |tx| Msg::Queue(edit, tx))
            .await
            .unwrap_err()
            .code,
        Reason::BrainFenced
    );
    assert!(fake.finish_turn(&bot, "done"));
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while host.store().fold(&bot).unwrap().active_run_id.is_some() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    // A refused message is ordered after the engine completion in the mailbox.
    assert!(send(&host, &bot, "still-blocked").await.is_err());
    gate.freeze(dir.path()).unwrap();
    let fold = host.store().fold(&bot).unwrap();
    assert_eq!(fold.queued_inputs.len(), 1);
    assert_eq!(fold.queued_inputs[0].input_id, queued.input_id);
    assert_eq!(fake.turn_inputs(&bot).len(), 1);
    send(&host, &user, "ordinary").await.unwrap();
    wait_turn(&user).await;
    assert!(fake.finish_turn(&user, "done"));
    gate.thaw(dir.path()).unwrap();
    host.send(&bot, Msg::Tick);
    wait_turn(&bot).await;
    assert_eq!(fake.turn_inputs(&bot).len(), 2);
    assert!(fake.finish_turn(&bot, "done"));
    host.shutdown().await;
}
