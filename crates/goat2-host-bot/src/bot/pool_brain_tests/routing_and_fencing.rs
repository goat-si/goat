use super::*;

#[test]
fn a_request_needing_a_sleeping_machine_gets_a_notice_naming_it() {
    let lease = PoolBrainLease {
        holder_machine: "m-b".into(),
        holder_node: 2,
        lease_seq: 2,
        fence: 9,
        ttl_ms: BRAIN_TTL_MS,
        acquired_at_ms: 0,
        expires_at_ms: 100,
        hand_back_to: None,
        pending_takeover: None,
    };
    let v = BrainView {
        lease: Some(lease),
        primary: Some("m-home".into()),
    };
    // m-home (the primary) does not hold the brain: asleep. m-b answers meanwhile.
    assert!(brain_asleep(&v, "m-home", 50));
    let n = failover_notice(
        &v,
        "m-b",
        "m-home",
        &[LocalNeed::Files, LocalNeed::Browser],
        50,
    )
    .unwrap();
    assert_eq!(n.sleeping_machine.as_deref(), Some("m-home"));
    assert_eq!(n.answered_by.as_deref(), Some("m-b"));
    assert_eq!(n.needs, [LocalNeed::Files, LocalNeed::Browser]);
    assert!(n.text.contains("m-home is asleep or offline"), "{}", n.text);
    assert!(n.text.contains("files, browser"), "{}", n.text);
    assert!(
        n.text.contains("m-b answers for the main bot"),
        "{}",
        n.text
    );
    let wire = serde_json::to_value(&n).unwrap();
    assert_eq!(wire["sleepingMachine"], "m-home");
    assert_eq!(wire["needs"][1], "browser");
    // Nothing machine-local, or the machine is this one, or it is awake: no notice.
    assert_eq!(failover_notice(&v, "m-b", "m-home", &[], 50), None);
    assert_eq!(
        failover_notice(&v, "m-home", "m-home", &[LocalNeed::Login], 50),
        None
    );
    assert_eq!(
        failover_notice(&v, "m-home", "m-b", &[LocalNeed::Login], 50),
        None
    );
    // The primary asked for it back: awake.
    let mut back = v.clone();
    back.lease.as_mut().unwrap().hand_back_to = Some("m-home".into());
    assert!(!brain_asleep(&back, "m-home", 50));
    // A lapsed holder that is not the primary is asleep too.
    let lapsed = BrainView {
        primary: None,
        ..v.clone()
    };
    assert!(brain_asleep(&lapsed, "m-b", 100));
    assert!(!brain_asleep(&lapsed, "m-c", 100));
}

/// The live path on a real control node: the join claims the main bot, the keeper takes the
/// brain, and the main bot's MCP writes (`user.send`) go out only under its confirmed fence: a
/// fence the record no longer has refuses the write and nothing reaches the thread.
#[tokio::test]
async fn the_main_bot_replies_only_under_the_fence_the_record_confirms() {
    use crate::api::McpHost;
    let dir = tempfile::tempdir().unwrap();
    let host = open_host_with(
        dir.path(),
        crate::engine::fake::FakeScript {
            auto_finish: false,
            ..Default::default()
        },
    )
    .await;
    let cp = crate::control_plane::ControlPlaneHandle::start(
        crate::control_plane::ControlPlaneConfig::standalone(
            dir.path().to_path_buf(),
            "m-solo".into(),
        ),
    )
    .await
    .unwrap();
    assert!(host.control_plane_slot().set(cp.clone()).is_ok());
    // The Pool on, the join run here (no background keeper races the test's own ticks).
    host.bot_services().pool_on.store(true, Ordering::Relaxed);
    let node = cp.node().unwrap();
    let join = pool::JoinCtx {
        machine: "m-solo".into(),
        node: node.id(),
        label: "solo".into(),
        pooled: false,
    };
    eventually("the join kept the main bot", async || {
        pool::reconcile(&host, &pool::NodeRecord(node.clone()), &join)
            .await
            .is_ok_and(|r| r.local_main == LocalMain::Kept)
    })
    .await;
    let me = BrainCtx {
        machine: "m-solo".into(),
        node: node.id(),
        role: PoolRole::Desktop,
    };
    keep_once(
        &host,
        &NodeBrain(node.clone()),
        &me,
        now_ms(),
        &Instant::now,
    )
    .await
    .unwrap();
    let held_now = held(&host).expect("this machine holds the brain");
    assert_eq!(
        node.read(|s| s.pool.brain_lease.clone())
            .await
            .unwrap()
            .fence,
        held_now.fence
    );

    // A run of the main bot, kept open.
    let main = host
        .bots_snapshot()
        .into_iter()
        .find(|b| b.role == BotRole::Main)
        .unwrap();
    let thread = main.session_thread_id.clone();
    host.command(ClientFrame::SendInput {
        machine: None,
        context_records: None,
        req_id: "r".into(),
        client_request_id: "hello".into(),
        thread_id: thread.clone(),
        text: "hello".into(),
        mode: goat2_contracts::InputMode::Followup,
        attachments: None,
        workspace_strategy: None,
        model_override: None,
    })
    .await
    .unwrap();
    let run = {
        let start = Instant::now();
        loop {
            if let Some(run) = host.runtime_of(&thread).and_then(|rt| rt.active_run) {
                break run;
            }
            assert!(start.elapsed() < Duration::from_secs(10), "no run");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    let caller = crate::api::Caller {
        thread_id: thread.clone(),
        kind: ThreadKind::Bot,
        run_id: run,
        process_generation: 1,
    };
    let send = |text: &str| crate::api::UserSendArgs {
        kind: NotifyKind::Ack,
        text: text.into(),
    };
    let sent_texts = || {
        host.store()
            .read_after(&thread, 0)
            .unwrap()
            .into_iter()
            .filter_map(|l| match l.event {
                goat2_contracts::LogEvent::UserNotified(n) => Some(n.text),
                _ => None,
            })
            .collect::<Vec<_>>()
    };

    // A fence the record does not have (as after a stand-in took over): refused, nothing sent.
    set_held(
        &host,
        Some(HeldBrain {
            fence: held_now.fence + 1_000,
            ..held_now.clone()
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let doorbell = crate::push::doorbell::Doorbell::spawn(
        crate::push::config::PushRelayConfig {
            base_url: format!("http://{}", listener.local_addr().unwrap()),
            account_override: None,
            suppress_window: Duration::ZERO,
        },
        Arc::new(crate::push::doorbell::PenCredentials {
            pen_home: dir.path().join("pen"),
            account_override: None,
        }),
        Arc::new(host.doorbell_gate()),
        crate::core::presence::system_probe(),
    );
    doorbell.ring(crate::push::doorbell::DoorbellEvent::new(
        crate::push::sign::PushKind::NeedsYou,
        thread.clone(),
        None,
    ));
    tokio::time::timeout(Duration::from_secs(10), async {
        while doorbell.stats().skipped_gate != 1 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert!(
        tokio::time::timeout(Duration::from_millis(100), listener.accept())
            .await
            .is_err()
    );
    // Reinstall the stale fence for the independent MCP assertion below.
    set_held(
        &host,
        Some(HeldBrain {
            fence: held_now.fence + 1_000,
            ..held_now.clone()
        }),
    );
    let refused = host.user_send(&caller, send("stale")).await;
    let text = serde_json::to_string(&refused).unwrap();
    assert!(text.contains("brain_fenced"), "{text}");
    assert!(!sent_texts().contains(&"stale".to_owned()));
    assert_eq!(held(&host), None);

    // The keeper renews; the reply goes out under the confirmed fence.
    keep_once(
        &host,
        &NodeBrain(node.clone()),
        &me,
        now_ms(),
        &Instant::now,
    )
    .await
    .unwrap();
    let ok = host.user_send(&caller, send("fenced")).await;
    let text = serde_json::to_string(&ok).unwrap();
    assert!(text.contains("\"sent\":true"), "{text}");
    assert!(sent_texts().contains(&"fenced".to_owned()));

    // The journal is lost: the record still holds the Pool, so the main bot is refused.
    std::fs::remove_file(pool::journal_path(dir.path())).unwrap();
    let refused = host
        .user_send(
            &caller,
            crate::api::UserSendArgs {
                kind: NotifyKind::Result,
                text: "journal lost".into(),
            },
        )
        .await;
    let text = serde_json::to_string(&refused).unwrap();
    assert!(text.contains("brain_fenced"), "{text}");
    assert!(!sent_texts().contains(&"journal lost".to_owned()));
    host.shutdown().await;
    cp.shutdown().await;
}

/// R2: the journal is lost and the control record this machine is configured into is not running
/// (stopped here; failed or superseded alike): membership cannot be read, so the main bot is
/// refused. With no control record at all it stays standalone.
#[tokio::test]
async fn a_lost_journal_with_a_record_that_is_not_running_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let host = open_host(dir.path()).await;
    host.bot_services().pool_on.store(true, Ordering::Relaxed);
    let thread = host
        .bots_snapshot()
        .into_iter()
        .find(|b| b.role == BotRole::Main)
        .unwrap()
        .session_thread_id;
    assert_eq!(
        output_allowed(&host, &thread).await,
        Ok(()),
        "no record: standalone"
    );
    let cp = crate::control_plane::ControlPlaneHandle::start(
        crate::control_plane::ControlPlaneConfig::standalone(
            dir.path().to_path_buf(),
            "m-solo".into(),
        ),
    )
    .await
    .unwrap();
    assert!(host.control_plane_slot().set(cp.clone()).is_ok());
    cp.shutdown().await;
    assert!(!cp.is_active());
    assert!(!pool::journal_path(dir.path()).exists());
    assert!(matches!(
        output_allowed(&host, &thread).await,
        Err(BrainRefusal::Unconfirmed(_))
    ));
    assert!(output_still_valid(&host, &thread).is_err());
    host.shutdown().await;
}

/// Final check P1: the takeover wait runs on the requester's monotonic clock. Record and wall
/// clocks jumping ahead (twice, here) do not shorten it; the monotonic clock moving one ttl does.
#[tokio::test]
async fn a_takeover_waits_on_the_monotonic_clock_however_far_the_wall_clock_jumps() {
    let dir = tempfile::tempdir().unwrap();
    let host = open_host(dir.path()).await;
    let shared = main_on_a();
    keep_once(&host, &Link::new(&shared), &desktop("m-a", 1), T0, &|| {
        mono_at(T0)
    })
    .await
    .unwrap();
    let link_b = Link::new(&shared);
    let b = desktop("m-b", 2);
    let frozen = mono_at(T0 + 1);
    // The lease lapsed on a clock that jumped; m-b asks: pending.
    for jump in [60_000, 75_000 + BRAIN_TTL_MS, 200_000] {
        let t = T0 + jump;
        shared.now.store(t, Ordering::SeqCst);
        keep_once(&host, &link_b, &b, t, &move || frozen)
            .await
            .unwrap();
        assert_eq!(
            held(&host),
            None,
            "jump {jump}: no takeover without waiting"
        );
        assert_eq!(shared.lease().holder_machine, "m-a");
    }
    // One ttl later on the monotonic clock: taken over.
    let t = T0 + 200_001;
    shared.now.store(t, Ordering::SeqCst);
    let later = frozen + Duration::from_millis(BRAIN_TTL_MS);
    keep_once(&host, &link_b, &b, t, &move || later)
        .await
        .unwrap();
    assert_eq!(held(&host).unwrap().machine, "m-b");
    host.shutdown().await;
}

/// S5c-C1b: a reply of the Pool's main bot on another model (a one-reply override) is sent only
/// under a fence the record confirms. Without the brain nothing reaches the engine and the input
/// waits for a resend; once this machine holds the brain the resent override runs on its model.
#[tokio::test]
async fn an_override_reply_of_the_main_bot_waits_for_the_brain_fence() {
    let dir = tempfile::tempdir().unwrap();
    let fake = Arc::new(crate::engine::fake::FakeEngine::new(Default::default()));
    let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
    let host = Host::open(
        {
            let mut opts = HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into());
            opts.bot_runtime = Some(crate::BotService::FACTORY);
            opts
        },
        Arc::new(store),
        fake.clone(),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    let main = host
        .bots_snapshot()
        .into_iter()
        .find(|b| b.role == BotRole::Main)
        .unwrap();
    let thread = main.session_thread_id.clone();
    let own = host.store().card(&thread).unwrap().engine.model_selection;
    let models: Vec<goat2_contracts::ServerProviderModel> = [own.model.as_str(), "gpt-override"]
        .iter()
        .map(|slug| {
            serde_json::from_value(serde_json::json!({
                "slug": slug, "name": slug, "isCustom": false, "capabilities": null
            }))
            .unwrap()
        })
        .collect();
    fake.set_probe(Ok(serde_json::from_value(serde_json::json!({
        "installed": true, "version": "1.0", "status": "ready",
        "auth": { "status": "authenticated" }, "models": models,
        "checkedAt": "2026-12-05T00:00:00Z"
    }))
    .unwrap()));
    host.command(
        serde_json::from_value(serde_json::json!({
            "type": "refresh_providers", "reqId": "r", "clientRequestId": "rp"
        }))
        .unwrap(),
    )
    .await
    .unwrap();
    eventually("the catalog lists the override model", async || {
        host.providers_service().current().is_some_and(|list| {
            list.iter().any(|e| {
                e.instance_id == own.instance_id
                    && e.probe.models.iter().any(|m| m.slug == "gpt-override")
            })
        })
    })
    .await;
    crate::bot::model_policy::set_enabled(&host, true);

    let cp = crate::control_plane::ControlPlaneHandle::start(
        crate::control_plane::ControlPlaneConfig::standalone(
            dir.path().to_path_buf(),
            "m-solo".into(),
        ),
    )
    .await
    .unwrap();
    assert!(host.control_plane_slot().set(cp.clone()).is_ok());
    host.bot_services().pool_on.store(true, Ordering::Relaxed);
    let node = cp.node().unwrap();
    let join = pool::JoinCtx {
        machine: "m-solo".into(),
        node: node.id(),
        label: "solo".into(),
        pooled: false,
    };
    eventually("the join kept the main bot", async || {
        pool::reconcile(&host, &pool::NodeRecord(node.clone()), &join)
            .await
            .is_ok_and(|r| r.local_main == LocalMain::Kept)
    })
    .await;
    assert!(held(&host).is_none(), "no brain yet");

    let model_override = goat2_contracts::ReplyModelOverride {
        selection: goat2_contracts::ModelSelection {
            instance_id: own.instance_id.clone(),
            model: "gpt-override".into(),
            options: None,
        },
        consent: None,
    };
    host.command(ClientFrame::SendInput {
        machine: None,
        context_records: None,
        req_id: "r".into(),
        client_request_id: "fenced-override".into(),
        thread_id: thread.clone(),
        text: "hello".into(),
        mode: goat2_contracts::InputMode::Followup,
        attachments: None,
        workspace_strategy: None,
        model_override: Some(Box::new(model_override)),
    })
    .await
    .unwrap();
    let finished = || {
        host.store()
            .read_after(&thread, 0)
            .unwrap()
            .into_iter()
            .filter_map(|l| match l.event {
                goat2_contracts::LogEvent::RunFinished(f) => Some(f),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let turns = || {
        fake.calls()
            .into_iter()
            .filter_map(|c| match c {
                crate::engine::fake::FakeCall::Turn {
                    thread_id, model, ..
                } if thread_id == thread => Some(model),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    eventually("the fenced run ended", async || !finished().is_empty()).await;
    let run = finished().remove(0);
    assert_eq!(run.outcome, goat2_contracts::RunOutcome::Failed);
    assert!(
        run.reason
            .as_deref()
            .is_some_and(|r| r.starts_with("not sent")),
        "{run:?}"
    );
    assert!(turns().is_empty(), "nothing reached the engine");

    // This machine takes the brain; the person resends: the override runs on its model.
    keep_once(
        &host,
        &NodeBrain(node.clone()),
        &desktop("m-solo", node.id()),
        now_ms(),
        &Instant::now,
    )
    .await
    .unwrap();
    assert!(held(&host).is_some());
    host.command(
        serde_json::from_value(serde_json::json!({
            "type": "resolve_request", "reqId": "rr", "clientRequestId": "rr",
            "threadId": thread, "requestId": format!("resend:{}", run.run_id), "outcome": "resend"
        }))
        .unwrap(),
    )
    .await
    .unwrap();
    eventually("the resent override ran", async || !turns().is_empty()).await;
    assert_eq!(turns(), ["gpt-override"]);
    host.shutdown().await;
}

/// C4: the main bot answers on its channel conversations too (a `kind: bot` thread whose parent is
/// its session thread and whose `botId` is its own), so those are gated like its session thread;
/// the same shape naming another bot is not. The host's router hook refuses a gated bot run and
/// passes everything else.
#[tokio::test]
async fn the_main_bots_channel_conversations_are_gated_like_its_session_thread() {
    use crate::api::McpHost;
    use goat2_contracts::{BotId, ItemId, ParentRef, RunId};
    let dir = tempfile::tempdir().unwrap();
    let host = open_host(dir.path()).await;
    let main = host
        .bots_snapshot()
        .into_iter()
        .find(|b| b.role == BotRole::Main)
        .unwrap();
    // Enrolled with no record running: a gated write is refused.
    write_journal(
        dir.path(),
        &JoinJournal {
            machine: Some("m-a".into()),
            enrolled: true,
            ..Default::default()
        },
    )
    .unwrap();
    let conversation = |id: &str, bot_id: BotId| {
        crate::core::commands::create_thread(
            &host,
            Some(ThreadId::new(id)),
            crate::core::commands::NewThread {
                kind: ThreadKind::Bot,
                title: "Slack: hi".into(),
                bot_id: Some(bot_id),
                parent: Some(ParentRef {
                    thread_id: main.session_thread_id.clone(),
                    by_item_id: ItemId::new(format!("slack-{id}")),
                    wake_policy: Default::default(),
                }),
                launched_by: None,
                bot_work_kind: None,
                side_chat_of: None,
                engine: crate::core::commands::engine_config(
                    &main.default_model_selection,
                    goat2_contracts::RuntimeMode::FullAccess,
                    dir.path().display().to_string(),
                ),
                project_id: None,
            },
        )
        .unwrap()
        .id
    };
    let slack = conversation("thr_slack_main", main.bot_id.clone());
    let forged = conversation("thr_slack_forged", BotId::new("another-bot"));
    assert_eq!(
        main_bot_of(&host, &slack).map(|b| b.bot_id),
        Some(main.bot_id.clone())
    );
    assert_eq!(main_bot_of(&host, &forged), None);

    let caller = |thread: &ThreadId, kind: ThreadKind| crate::api::Caller {
        thread_id: thread.clone(),
        run_id: RunId::new("run"),
        process_generation: 1,
        kind,
    };
    let fenced = |r: Result<(), crate::api::SurfaceResult>| match r {
        Err(crate::api::SurfaceResult::Error { error }) => error.reason == "brain_fenced",
        _ => false,
    };
    // The Pool off: nothing is gated, on any thread.
    for thread in [&main.session_thread_id, &slack] {
        assert_eq!(output_allowed(&host, thread).await, Ok(()));
        assert!(
            host.brain_fence(&caller(thread, ThreadKind::Bot), "user.send")
                .await
                .is_ok()
        );
    }
    host.bot_services().pool_on.store(true, Ordering::Relaxed);
    for thread in [&main.session_thread_id, &slack] {
        assert!(matches!(
            output_allowed(&host, thread).await,
            Err(BrainRefusal::Unconfirmed(_))
        ));
        assert!(fenced(
            host.brain_fence(&caller(thread, ThreadKind::Bot), "memory.remember")
                .await
        ));
        assert!(output_still_valid(&host, thread).is_err());
    }
    assert_eq!(output_allowed(&host, &forged).await, Ok(()));
    assert!(
        host.brain_fence(&caller(&forged, ThreadKind::Bot), "user.send")
            .await
            .is_ok()
    );
    // A caller that is not a bot run never asks the brain.
    assert!(
        host.brain_fence(
            &caller(&main.session_thread_id, ThreadKind::User),
            "user.send"
        )
        .await
        .is_ok()
    );
    host.shutdown().await;
}

/// C4: the fence an agent write to another machine carries is the held lease, and only while the
/// permit its write fence recorded is still good under that same fence; outside a Pool, for
/// another thread or with the Pool off it carries none.
#[tokio::test]
async fn a_dispatch_carries_the_held_fence_only_while_its_permit_is_good() {
    let dir = tempfile::tempdir().unwrap();
    let host = open_host(dir.path()).await;
    let main = host
        .bots_snapshot()
        .into_iter()
        .find(|b| b.role == BotRole::Main)
        .unwrap();
    let thread = main.session_thread_id.clone();
    let good = |fence| {
        Some(Some(BrainPermit {
            until: Instant::now() + Duration::from_secs(60),
            until_wall_ms: now_ms() + 60_000,
            fence,
        }))
    };
    let lease = HeldBrain {
        machine: "m-a".into(),
        lease_seq: 1,
        fence: 7,
        expires_at_ms: now_ms() + 15_000,
    };
    set_held(&host, Some(lease.clone()));
    set_permit(&host, &thread, good(7));
    // The Pool off: no fence, whatever is held.
    assert_eq!(dispatch_fence(&host, &thread), Ok(None));

    host.bot_services().pool_on.store(true, Ordering::Relaxed);
    assert_eq!(
        dispatch_fence(&host, &thread),
        Ok(Some(PeerBrainFence {
            bot_id: main.bot_id.to_string(),
            machine: "m-a".into(),
            fence: 7,
        }))
    );
    assert_eq!(
        reusable_permit(&host, &thread, "m-a").map(|p| p.fence),
        Some(7)
    );
    assert_eq!(reusable_permit(&host, &thread, "m-b"), None);
    // Another thread (not the main bot's): not gated.
    assert_eq!(dispatch_fence(&host, &ThreadId::new("thr_other")), Ok(None));
    // Not in a Pool (the write fence passed it ungated).
    set_permit(&host, &thread, Some(None));
    assert_eq!(dispatch_fence(&host, &thread), Ok(None));
    // The permit ran out.
    set_permit(
        &host,
        &thread,
        Some(Some(BrainPermit {
            until: Instant::now() + Duration::from_secs(60),
            until_wall_ms: now_ms() - 1,
            fence: 7,
        })),
    );
    assert_eq!(dispatch_fence(&host, &thread), Err(BrainRefusal::Expired));
    assert_eq!(reusable_permit(&host, &thread, "m-a"), None);
    // The permit is for a fence this machine no longer holds (another grant since).
    set_permit(&host, &thread, good(6));
    assert_eq!(
        dispatch_fence(&host, &thread),
        Err(BrainRefusal::Stale { holder: None })
    );
    assert_eq!(reusable_permit(&host, &thread, "m-a"), None);
    set_held(&host, None);
    set_permit(&host, &thread, good(7));
    assert_eq!(
        dispatch_fence(&host, &thread),
        Err(BrainRefusal::Stale { holder: None })
    );
    // No write fence preceded it.
    set_permit(&host, &thread, None);
    assert!(matches!(
        dispatch_fence(&host, &thread),
        Err(BrainRefusal::Unconfirmed(_))
    ));
    host.shutdown().await;
}

/// C4: the receiver confirms a fence only as the live lease of the Pen-proved sender with the
/// margin to spare, by a quorum check now; a fence naming another machine, the Pool off there, no
/// record, no quorum, a stale fence and a lease about to end are refused.
#[tokio::test]
async fn the_receivers_check_needs_the_senders_live_lease_with_the_margin() {
    let dir = tempfile::tempdir().unwrap();
    let host = open_host(dir.path()).await;
    let shared = main_on_a();
    let link = Link::new(&shared);
    let a = desktop("m-a", 1);
    tick(&host, &link, &a, T0).await.unwrap();
    let lease = shared.lease();
    let claim = |machine: &str, fence: u64| PeerBrainFence {
        bot_id: "goat".into(),
        machine: machine.into(),
        fence,
    };
    let ok = claim("m-a", lease.fence);
    assert_eq!(
        verify_fence_with(Some(&link), true, "m-a", &ok)
            .await
            .map(|_| ()),
        Ok(())
    );
    assert_eq!(
        verify_fence_with(Some(&link), true, "m-b", &ok).await,
        Err(PeerFenceRefusal::Mismatch {
            claimed: "m-a".into()
        })
    );
    assert_eq!(
        verify_fence_with(Some(&link), false, "m-a", &ok).await,
        Err(PeerFenceRefusal::PoolOff)
    );
    assert!(matches!(
        verify_fence_with(None::<&Link>, true, "m-a", &ok).await,
        Err(PeerFenceRefusal::Unverified(_))
    ));
    assert_eq!(
        verify_fence_with(Some(&link), true, "m-a", &claim("m-a", lease.fence + 1)).await,
        Err(PeerFenceRefusal::Fenced {
            holder: Some("m-a".into())
        })
    );
    link.cut.store(true, Ordering::SeqCst);
    assert!(matches!(
        verify_fence_with(Some(&link), true, "m-a", &ok).await,
        Err(PeerFenceRefusal::Unverified(_))
    ));
    link.cut.store(false, Ordering::SeqCst);
    // Within the margin of the lease's end: refused (the sender's lease may lapse mid-write).
    shared.now.store(
        lease.expires_at_ms - BRAIN_CHECK_MARGIN_MS,
        Ordering::SeqCst,
    );
    assert_eq!(
        verify_fence_with(Some(&link), true, "m-a", &ok).await,
        Err(PeerFenceRefusal::Fenced { holder: None })
    );
    host.shutdown().await;
}
