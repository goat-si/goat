use super::*;

#[tokio::test]
async fn wait_promotion_succeeds_even_when_pool_brain_permit_expired_and_subsequent_write_fences() {
    use crate::api::{Caller, McpHost, SurfaceResult, ThreadWaitArgs, UserSendArgs};
    use crate::core::commands::{NewThread, create_thread};
    use goat2_contracts::{InputMode, ThreadKind};
    let dir = tempfile::tempdir().unwrap();
    let host = open_host_with(
        dir.path(),
        crate::engine::fake::FakeScript {
            auto_finish: false,
            ..Default::default()
        },
    )
    .await;
    let main = host
        .bots_snapshot()
        .into_iter()
        .find(|bot| bot.role == BotRole::Main)
        .unwrap();
    let thread = main.session_thread_id.clone();
    let send_input = |key: &str| ClientFrame::SendInput {
        machine: None,
        context_records: None,
        req_id: key.into(),
        client_request_id: key.into(),
        thread_id: thread.clone(),
        text: key.into(),
        mode: InputMode::Followup,
        attachments: None,
        workspace_strategy: None,
        model_override: None,
    };
    host.command(send_input("start-promotion")).await.unwrap();
    let caller = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Some(rt) = host.runtime_of(&thread)
                && let Some(run_id) = rt.active_run
            {
                break Caller {
                    thread_id: thread.clone(),
                    kind: ThreadKind::Bot,
                    run_id,
                    process_generation: rt.process_generation,
                };
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("bot run started");
    let bot_card = host.store().card(&thread).unwrap();
    let target = create_thread(
        &host,
        None,
        NewThread {
            project_id: None,
            kind: ThreadKind::User,
            side_chat_of: None,
            title: "watched".into(),
            bot_id: None,
            parent: None,
            launched_by: None,
            engine: bot_card.engine,
            bot_work_kind: None,
        },
    )
    .unwrap()
    .id;
    host.runtime_update(&target, |rt| rt.busy = true);
    let args = ThreadWaitArgs {
        thread_id: target,
        timeout_ms: Some(10_000),
        host: None,
        run_id: None,
        until_delegated_work_settled: None,
        after_seq: None,
        input_id: None,
        return_reply: None,
    };
    let mut wait = Box::pin(host.thread_wait(&caller, args));
    assert!(futures_util::poll!(&mut wait).is_pending());
    write_journal(
        dir.path(),
        &JoinJournal {
            machine: Some("m-a".into()),
            main: Some(MainRef {
                bot_id: main.bot_id.to_string(),
                machine: "m-a".into(),
            }),
            local_main: LocalMain::Kept,
            ..Default::default()
        },
    )
    .unwrap();
    host.bot_services().pool_on.store(true, Ordering::Relaxed);
    set_permit(
        &host,
        &thread,
        Some(Some(BrainPermit {
            until: Instant::now() + Duration::from_secs(60),
            until_wall_ms: now_ms() - 1,
            fence: 1,
        })),
    );
    assert_eq!(
        output_still_valid(&host, &thread),
        Err(BrainRefusal::Expired)
    );
    let before = host
        .user_send(
            &caller,
            UserSendArgs {
                kind: NotifyKind::Ack,
                text: "fenced before promotion".into(),
            },
        )
        .await;
    assert!(
        matches!(before, SurfaceResult::Error { ref error } if error.reason == "brain_fenced"),
        "{before:?}"
    );
    set_permit(
        &host,
        &thread,
        Some(Some(BrainPermit {
            until: Instant::now() + Duration::from_secs(60),
            until_wall_ms: now_ms() - 1,
            fence: 1,
        })),
    );
    host.command(send_input("followup-promotion"))
        .await
        .unwrap();
    let SurfaceResult::Ok { value, .. } = tokio::time::timeout(Duration::from_secs(2), &mut wait)
        .await
        .expect("wait promoted")
    else {
        panic!("wait failed")
    };
    assert_eq!(value["released"], "promoted_to_background");
    let write = host
        .user_send(
            &caller,
            UserSendArgs {
                kind: NotifyKind::Ack,
                text: "fenced".into(),
            },
        )
        .await;
    assert!(
        matches!(write, SurfaceResult::Error { ref error } if error.reason == "brain_fenced"),
        "{write:?}"
    );
    host.shutdown().await;
}

#[tokio::test]
async fn unconfirmed_brain_refuses_promise_notice_and_child_fallback() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
    let mut options = HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into());
    options.bot_runtime = Some(crate::BotService::FACTORY);
    options.bot_guards.child_result_fallback_after = Duration::from_millis(100);
    options.bot_guards.check_every = Duration::from_millis(20);
    let host = Host::open(
        options,
        Arc::new(store),
        Arc::new(crate::engine::fake::FakeEngine::new(Default::default())),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    let thread = host
        .bots_snapshot()
        .into_iter()
        .find(|b| b.role == BotRole::Main)
        .unwrap()
        .session_thread_id;
    crate::bot::guards::watch(
        &host,
        &thread,
        &goat2_contracts::InputId::new("human"),
        crate::bot::receipt_lang::ReceiptLang::En,
    );
    let run = goat2_contracts::RunId::new("test-run");
    host.append(
        &thread,
        vec![
            goat2_contracts::LogEvent::InputAccepted(goat2_contracts::InputAccepted {
                input_id: goat2_contracts::InputId::new("human"),
                from: goat2_contracts::InputSource::User,
                mode: goat2_contracts::InputMode::Followup,
                text: "check".into(),
                attachments: vec![],
                context_records: vec![],
                client_request_id: "human".into(),
                created_by: None,
                sender_thread_id: None,
                creation_source: None,
                kind: None,
                source: None,
                request_hash: None,
                starts_run: true,
                model_override: None,
            }),
            goat2_contracts::LogEvent::RunStarted(goat2_contracts::RunStarted {
                run_id: run.clone(),
                input_ids: vec![goat2_contracts::InputId::new("human")],
                generation: 1,
                engine_ref: None,
            }),
            goat2_contracts::LogEvent::InputDelivered(goat2_contracts::InputDelivered {
                input_id: goat2_contracts::InputId::new("human"),
                run_id: run.clone(),
                delivered_as: goat2_contracts::DeliveredAs::Turn,
                outcome: goat2_contracts::DeliveryOutcome::Accepted,
            }),
            goat2_contracts::LogEvent::RunFinished(goat2_contracts::RunFinished {
                run_id: run.clone(),
                outcome: goat2_contracts::RunOutcome::Completed,
                stopped_by: None,
                reason: None,
                token_usage: None,
                model_unavailable: None,
            }),
        ],
    )
    .unwrap();
    crate::bot::guards::check_promise(&host, &thread, &run, "I'll check later.").await;
    tokio::time::timeout(Duration::from_secs(10), async {
        while !host.store().read_after(&thread, 0).unwrap().iter().any(|line| {
            matches!(&line.event, goat2_contracts::LogEvent::InputAccepted(input) if input.client_request_id == "guard:fake-async-promise:test-run")
        }) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }).await.unwrap();
    write_journal(
        dir.path(),
        &JoinJournal {
            machine: Some("m-a".into()),
            enrolled: true,
            ..Default::default()
        },
    )
    .unwrap();
    host.bot_services().pool_on.store(true, Ordering::Relaxed);
    crate::bot::guards::check_promise(&host, &thread, &run, "I'll check later.").await;
    let outcome = crate::core::ChildOutcome {
        child_thread_id: ThreadId::new("child"),
        child_run_id: None,
        status: goat2_contracts::ChildResultStatus::Completed,
        summary: "done".into(),
        cursor: goat2_contracts::ThreadCursor {
            epoch: goat2_contracts::Epoch::new("e"),
            seq: 0,
        },
    };
    crate::bot::guards::watch_child_report(
        &host,
        &thread,
        &outcome,
        "child",
        &goat2_contracts::InputId::new("wake"),
        None,
    );
    tokio::time::sleep(Duration::from_millis(500)).await;
    let lines = host.store().read_after(&thread, 0).unwrap();
    assert!(!lines.iter().any(|line| matches!(&line.event, goat2_contracts::LogEvent::UserNotified(n) if n.kind == NotifyKind::Notice || (n.kind == NotifyKind::Result && n.source == Some(goat2_contracts::NotificationSource::Fallback)))));
    host.shutdown().await;
}

/// ① the main bot's machine sleeps, the online desktop takes the brain; ② the woken machine's
/// main bot is fenced (every request answered exactly once); the brain goes back to it after the
/// stand-in's lease runs out, and the stand-in is fenced from then on.
#[tokio::test]
async fn the_woken_main_machine_never_answers_a_request_its_stand_in_answers() {
    let (dir_a, dir_b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (host_a, host_b) = (open_host(dir_a.path()).await, open_host(dir_b.path()).await);
    let shared = main_on_a();
    let (link_a, link_b) = (Link::new(&shared), Link::new(&shared));
    let (a, b) = (desktop("m-a", 1), desktop("m-b", 2));
    let both = [(&host_a, &link_a, "m-a"), (&host_b, &link_b, "m-b")];
    let answered = AtomicU64::new(0);

    // m-a holds the brain; m-b sees it there.
    assert_eq!(
        tick(&host_a, &link_a, &a, T0).await.unwrap(),
        MainRoute::TakeOver { lapsed: None }
    );
    assert!(matches!(
        tick(&host_b, &link_b, &b, T0).await.unwrap(),
        MainRoute::There { ref machine, .. } if machine == "m-a"
    ));
    assert_eq!(answer(&both, &answered).await, ["m-a"]);
    let first = held(&host_a).unwrap();

    // m-a sleeps; its lease runs out on the record's clock; m-b asks, waits one ttl of its own
    // clock (nobody answers meanwhile), then takes over.
    link_a.cut.store(true, Ordering::SeqCst);
    let t0 = T0 + BRAIN_TTL_MS + 1;
    shared.now.store(t0, Ordering::SeqCst);
    assert_eq!(
        tick(&host_b, &link_b, &b, t0).await.unwrap(),
        MainRoute::TakeOver {
            lapsed: Some("m-a".into())
        }
    );
    assert_eq!(held(&host_b), None);
    assert!(answer(&both, &answered).await.is_empty());
    let t1 = t0 + BRAIN_TTL_MS;
    shared.now.store(t1, Ordering::SeqCst);
    tick(&host_b, &link_b, &b, t1).await.unwrap();
    let stand_in = held(&host_b).unwrap();
    assert_eq!(stand_in.lease_seq, first.lease_seq + 1);
    assert!(stand_in.fence > first.fence);
    // m-a still believes it holds the brain, but cannot confirm it: it sends nothing.
    assert_eq!(held(&host_a), Some(first.clone()));
    assert_eq!(answer(&both, &answered).await, ["m-b"]);

    // m-a wakes: its old fence is stale, it learns who answers, and it sends nothing.
    link_a.cut.store(false, Ordering::SeqCst);
    assert_eq!(
        gate(&host_a, &link_a, "m-a").await.map(|_| ()),
        Err(BrainRefusal::Stale {
            holder: Some("m-b".into())
        })
    );
    assert_eq!(held(&host_a), None);
    assert_eq!(answer(&both, &answered).await, ["m-b"]);
    // As the main bot's machine it asks for the brain back; the stand-in keeps answering until
    // its lease runs out, and is not extended any more.
    let t2 = t1 + 1_000;
    shared.now.store(t2, Ordering::SeqCst);
    assert_eq!(
        tick(&host_a, &link_a, &a, t2).await.unwrap(),
        MainRoute::AskBack {
            holder: "m-b".into()
        }
    );
    assert_eq!(shared.lease().hand_back_to.as_deref(), Some("m-a"));
    let t3 = t2 + 4_000;
    shared.now.store(t3, Ordering::SeqCst);
    tick(&host_b, &link_b, &b, t3).await.unwrap();
    assert_eq!(shared.lease().expires_at_ms, stand_in.expires_at_ms);
    assert_eq!(answer(&both, &answered).await, ["m-b"]);

    // Within the margin of its end the stand-in no longer answers either: nobody does, briefly.
    let t4 = stand_in.expires_at_ms - BRAIN_CHECK_MARGIN_MS;
    shared.now.store(t4, Ordering::SeqCst);
    assert!(answer(&both, &answered).await.is_empty());
    // Then m-a takes it back with the next seq, after its own one-ttl wait (reserved for it); the
    // stand-in is fenced.
    let t5 = stand_in.expires_at_ms;
    shared.now.store(t5, Ordering::SeqCst);
    assert!(matches!(
        tick(&host_a, &link_a, &a, t5).await.unwrap(),
        MainRoute::TakeOver { .. }
    ));
    assert_eq!(held(&host_a), None);
    assert!(answer(&both, &answered).await.is_empty());
    let t6 = t5 + BRAIN_TTL_MS;
    shared.now.store(t6, Ordering::SeqCst);
    tick(&host_a, &link_a, &a, t6).await.unwrap();
    assert_eq!(held(&host_a).unwrap().lease_seq, stand_in.lease_seq + 1);
    assert_eq!(answer(&both, &answered).await, ["m-a"]);
    assert_eq!(held(&host_b), None, "the stand-in's stale fence is dropped");
    // Nine requests: five answered once each, four (takeover waits, the stand-in's last margin)
    // by nobody; never two answers for one request.
    assert_eq!(answered.load(Ordering::SeqCst), 5);
    host_a.shutdown().await;
    host_b.shutdown().await;
}

/// ③ The holder cut off from the quorum sends nothing, although its lease has time left.
#[tokio::test]
async fn without_a_quorum_the_holder_sends_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let host = open_host(dir.path()).await;
    let shared = main_on_a();
    let link = Link::new(&shared);
    tick(&host, &link, &desktop("m-a", 1), T0).await.unwrap();
    assert!(gate(&host, &link, "m-a").await.is_ok());
    link.cut.store(true, Ordering::SeqCst);
    let refused = gate(&host, &link, "m-a").await.unwrap_err();
    assert!(
        matches!(refused, BrainRefusal::Unconfirmed(_)),
        "{refused:?}"
    );
    assert!(refused.to_string().starts_with("not sent:"));
    // The keeper cannot renew either; it keeps what it held, the gate still decides.
    assert!(
        tick(&host, &link, &desktop("m-a", 1), T0 + 5_000)
            .await
            .is_err()
    );
    assert!(gate(&host, &link, "m-a").await.is_err());
    host.shutdown().await;
}

/// ④ A worker's keeper never asks for the brain, whatever the record shows.
#[tokio::test]
async fn a_worker_never_asks_for_the_brain() {
    let dir = tempfile::tempdir().unwrap();
    let host = open_host(dir.path()).await;
    let shared = main_on_a();
    let link = Link::new(&shared);
    let worker = BrainCtx {
        machine: "cc-1".into(),
        node: 7,
        role: PoolRole::Worker,
    };
    assert!(matches!(
        tick(&host, &link, &worker, T0).await.unwrap(),
        MainRoute::Unavailable(_)
    ));
    tick(&host, &Link::new(&shared), &desktop("m-a", 1), T0)
        .await
        .unwrap();
    let asked = shared.acquires.load(Ordering::SeqCst);
    assert!(matches!(
        tick(&host, &link, &worker, T0 + BRAIN_TTL_MS + 1)
            .await
            .unwrap(),
        MainRoute::Unavailable(_)
    ));
    assert_eq!(shared.acquires.load(Ordering::SeqCst), asked, "no acquire");
    // A worker that holds the Pool's main bot (W2-Pool-1 keeps it there) still answers for it.
    let mut j = JoinJournal {
        role: PoolRole::Worker,
        ..Default::default()
    };
    assert_eq!(brain_role(&j), PoolRole::Worker);
    j.local_main = LocalMain::Kept;
    assert_eq!(brain_role(&j), PoolRole::Desktop);
    host.shutdown().await;
}

/// ⑤ With the switch off the main bot is never gated, even with a Pool journal and no record;
/// on, outside a Pool nothing changes, and in a Pool without a running record it is refused.
#[tokio::test]
async fn the_switch_off_gates_nothing_and_on_it_fails_closed_without_a_record() {
    let dir = tempfile::tempdir().unwrap();
    let host = open_host(dir.path()).await;
    let main = host
        .bots_snapshot()
        .into_iter()
        .find(|b| b.role == BotRole::Main)
        .unwrap();
    let thread = main.session_thread_id.clone();
    write_journal(
        dir.path(),
        &JoinJournal {
            machine: Some("m-a".into()),
            main: Some(MainRef {
                bot_id: main.bot_id.to_string(),
                machine: "m-a".into(),
            }),
            local_main: LocalMain::Kept,
            ..Default::default()
        },
    )
    .unwrap();
    assert!(!host.bot_services().pool_on.load(Ordering::Relaxed));
    assert_eq!(output_allowed(&host, &thread).await, Ok(()));
    assert_eq!(crate::bot::output_allowed(&host, &thread).await, Ok(()));
    assert_eq!(output_still_valid(&host, &thread), Ok(()));

    host.bot_services().pool_on.store(true, Ordering::Relaxed);
    assert!(matches!(
        output_allowed(&host, &thread).await,
        Err(BrainRefusal::Unconfirmed(_))
    ));
    // A member bot is not the main bot: never gated.
    let member = host
        .command(ClientFrame::CreateBot {
            runtime_mode: None,
            machine: None,
            req_id: "r".into(),
            client_request_id: "create-ops".into(),
            name: "Ops".into(),
            purpose: "Test".into(),
            face: goat2_contracts::BotFace {
                shape: "circle".into(),
                color: "#225588".into(),
                goat: false,
            },
            model_selection: goat2_contracts::ModelSelection {
                instance_id: goat2_contracts::ProviderInstanceId::new("codex"),
                model: "gpt-5".into(),
                options: None,
            },
            approved_fallbacks: None,
        })
        .await
        .unwrap();
    let member = host.bot(&member.bot_id.unwrap()).unwrap();
    assert_eq!(
        output_allowed(&host, &member.session_thread_id).await,
        Ok(())
    );
    // Enrolled before the claim's answer was saved (a run cut off there): in a Pool, refused.
    write_journal(
        dir.path(),
        &JoinJournal {
            machine: Some("m-a".into()),
            enrolled: true,
            ..Default::default()
        },
    )
    .unwrap();
    assert!(matches!(
        output_allowed(&host, &thread).await,
        Err(BrainRefusal::Unconfirmed(_))
    ));
    assert!(output_still_valid(&host, &thread).is_err());
    // Not in a Pool (never enrolled, no record running): not gated.
    write_journal(dir.path(), &JoinJournal::default()).unwrap();
    assert_eq!(output_allowed(&host, &thread).await, Ok(()));
    assert_eq!(output_still_valid(&host, &thread), Ok(()));
    host.shutdown().await;
}

/// A machine whose clock runs ahead of the record's by more than the bound neither takes the
/// brain nor gets a live answer; back in line, it does.
#[tokio::test]
async fn a_machine_with_a_wrong_clock_neither_takes_the_brain_nor_answers() {
    let dir = tempfile::tempdir().unwrap();
    let host = open_host(dir.path()).await;
    let shared = main_on_a();
    let link = Link::new(&shared);
    link.ahead.store(MAX_BRAIN_SKEW_MS + 1, Ordering::SeqCst);
    let err = tick(&host, &link, &desktop("m-a", 1), T0)
        .await
        .unwrap_err();
    assert!(err.contains("clock"), "{err}");
    assert_eq!(held(&host), None);
    link.ahead.store(0, Ordering::SeqCst);
    tick(&host, &link, &desktop("m-a", 1), T0).await.unwrap();
    assert!(gate(&host, &link, "m-a").await.is_ok());
    link.ahead.store(MAX_BRAIN_SKEW_MS + 1, Ordering::SeqCst);
    assert!(matches!(
        gate(&host, &link, "m-a").await,
        Err(BrainRefusal::Stale { .. })
    ));
    host.shutdown().await;
}

/// A live answer is good for the time the lease had left minus the margin, from before the check
/// was sent, on both clocks; a machine that paused or slept past it writes nothing.
#[tokio::test]
async fn a_write_after_its_permit_ran_out_is_refused() {
    let lease = PoolBrainLease {
        holder_machine: "m-a".into(),
        holder_node: 1,
        lease_seq: 1,
        fence: 7,
        ttl_ms: BRAIN_TTL_MS,
        acquired_at_ms: 0,
        expires_at_ms: 20_000,
        hand_back_to: None,
        pending_takeover: None,
    };
    let answer = BrainFence {
        live: true,
        lease: Some(lease.clone()),
        checked_at_ms: 10_000,
    };
    let sent = Instant::now();
    let p = super::permit_of(&answer, sent, 1_000_000).unwrap();
    // 20_000 - 10_000 - margin.
    let left = 10_000 - BRAIN_CHECK_MARGIN_MS;
    assert_eq!(p.until, sent + Duration::from_millis(left));
    assert_eq!(p.until_wall_ms, 1_000_000 + left);
    assert!(p.valid_at(sent, 1_000_000 + left - 1));
    // Slept: the monotonic clock stood still, the wall clock did not.
    assert!(!p.valid_at(sent, 1_000_000 + left));
    // Paused (or the wall clock stepped back): the monotonic clock ran out.
    assert!(!p.valid_at(sent + Duration::from_millis(left), 0));
    // A dead answer, or one with no time past the margin, gives no permit.
    assert_eq!(
        super::permit_of(
            &BrainFence {
                live: false,
                ..answer.clone()
            },
            sent,
            0
        ),
        None
    );
    assert_eq!(
        super::permit_of(
            &BrainFence {
                checked_at_ms: 16_000,
                ..answer.clone()
            },
            sent,
            0
        ),
        None
    );

    // On the host: the write is refused once the permit its fence check gave has ended.
    let dir = tempfile::tempdir().unwrap();
    let host = open_host(dir.path()).await;
    host.bot_services().pool_on.store(true, Ordering::Relaxed);
    let main = host
        .bots_snapshot()
        .into_iter()
        .find(|b| b.role == BotRole::Main)
        .unwrap();
    let thread = main.session_thread_id.clone();
    set_permit(
        &host,
        &thread,
        Some(Some(BrainPermit {
            until: Instant::now() + Duration::from_secs(60),
            until_wall_ms: now_ms() + 60_000,
            fence: 1,
        })),
    );
    assert_eq!(output_still_valid(&host, &thread), Ok(()));
    set_permit(
        &host,
        &thread,
        Some(Some(BrainPermit {
            until: Instant::now() + Duration::from_secs(60),
            until_wall_ms: now_ms() - 1,
            fence: 1,
        })),
    );
    assert_eq!(
        output_still_valid(&host, &thread),
        Err(BrainRefusal::Expired)
    );
    // No check preceded it (or the check was refused): refused.
    set_permit(&host, &thread, None);
    assert!(matches!(
        output_still_valid(&host, &thread),
        Err(BrainRefusal::Unconfirmed(_))
    ));
    host.shutdown().await;
}

#[test]
fn routing_follows_the_live_lease_and_the_primary() {
    let lease = |holder: &str, expires_at_ms, hand_back_to: Option<&str>| PoolBrainLease {
        holder_machine: holder.into(),
        holder_node: 1,
        lease_seq: 4,
        fence: 40,
        ttl_ms: BRAIN_TTL_MS,
        acquired_at_ms: 0,
        expires_at_ms,
        hand_back_to: hand_back_to.map(str::to_owned),
        pending_takeover: None,
    };
    let view = |l: Option<PoolBrainLease>, primary: Option<&str>| BrainView {
        lease: l,
        primary: primary.map(str::to_owned),
    };
    let d = PoolRole::Desktop;
    // Held here.
    let v = view(Some(lease("m-a", 100, None)), Some("m-a"));
    assert_eq!(
        route_main_request(&v, "m-a", d, 50),
        MainRoute::Here { fence: 40 }
    );
    // Held elsewhere, this machine not the primary.
    assert_eq!(
        route_main_request(&v, "m-b", d, 50),
        MainRoute::There {
            machine: "m-a".into(),
            until_ms: 100
        }
    );
    // Lapsed: any desktop takes over; a worker cannot.
    assert_eq!(
        route_main_request(&v, "m-b", d, 100),
        MainRoute::TakeOver {
            lapsed: Some("m-a".into())
        }
    );
    match route_main_request(&v, "cc-1", PoolRole::Worker, 100) {
        MainRoute::Unavailable(n) => {
            assert_eq!(n.sleeping_machine.as_deref(), Some("m-a"));
            assert_eq!(n.answered_by, None);
        }
        other => panic!("{other:?}"),
    }
    // The primary, awake while a stand-in holds it, asks back once.
    let v = view(Some(lease("m-b", 100, None)), Some("m-a"));
    assert_eq!(
        route_main_request(&v, "m-a", d, 50),
        MainRoute::AskBack {
            holder: "m-b".into()
        }
    );
    let v = view(Some(lease("m-b", 100, Some("m-a"))), Some("m-a"));
    assert!(matches!(
        route_main_request(&v, "m-a", d, 50),
        MainRoute::There { .. }
    ));
    // Nobody ever held it.
    assert_eq!(
        route_main_request(&view(None, None), "m-a", d, 0),
        MainRoute::TakeOver { lapsed: None }
    );
}
