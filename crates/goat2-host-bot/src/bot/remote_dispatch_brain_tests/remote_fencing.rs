use super::*;

#[tokio::test]
async fn remote_promoted_close_preserves_inflight_answer() {
    promoted_remote_close_case(false, true).await;
}

#[tokio::test]
async fn remote_promoted_uncovered_closes_without_wake_promise() {
    promoted_remote_close_case(false, false).await;
}

#[tokio::test]
async fn remote_promoted_covered_closes_with_wake_promise() {
    promoted_remote_close_case(true, false).await;
}

#[tokio::test]
async fn promoted_local_launch_reply_uses_existing_watcher_once() {
    use crate::core::commands::{NewThread, create_thread};
    let dir = tempfile::tempdir().unwrap();
    let host = open_host(dir.path(), SENDER).await;
    let parent = host
        .bots_snapshot()
        .into_iter()
        .find(|b| b.role == BotRole::Main)
        .unwrap()
        .session_thread_id;
    let caller = active(&host, &parent, ThreadKind::Bot);
    let engine = host.store().card(&parent).unwrap().engine;
    let target = create_thread(
        &host,
        None,
        NewThread {
            project_id: None,
            kind: ThreadKind::User,
            side_chat_of: None,
            title: "local launch".into(),
            bot_id: None,
            parent: None,
            launched_by: None,
            engine,
            bot_work_kind: None,
        },
    )
    .unwrap()
    .id;
    let run = RunId::new("local-launch-run");
    host.append(
        &target,
        vec![goat2_contracts::LogEvent::RunStarted(
            goat2_contracts::RunStarted {
                run_id: run.clone(),
                input_ids: Vec::new(),
                generation: 1,
                engine_ref: None,
            },
        )],
    )
    .unwrap();
    host.runtime_update(&target, |rt| rt.busy = true);
    insert_local_launch(
        host.remote_dispatch_service(),
        target.to_string(),
        LocalLaunchBinding {
            thread_id: target.clone(),
            launcher_thread_id: parent.clone(),
            correlation_id: "test-correlation".into(),
            notify_on_completion: true,
            report_delivery: ReportDeliveryMode::Wake,
            next_report_seq: 0,
            report_receipts: Default::default(),
            created_at: crate::util::now_rfc3339(),
            completion_seq: None,
        },
    );
    spawn_local_completion_watcher(
        host.clone(),
        target.clone(),
        parent.clone(),
        "test-correlation".into(),
        true,
        None,
    );
    let (mut live, _) = host.test_watch(&parent);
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
    let mut wait = Box::pin(host.thread_wait(&caller, args));
    assert!(futures_util::poll!(&mut wait).is_pending());
    let args = ThreadWaitArgs {
        thread_id: target.clone(),
        timeout_ms: Some(10_000),
        host: None,
        run_id: None,
        until_delegated_work_settled: None,
        after_seq: None,
        input_id: None,
        return_reply: None,
    };
    let mut outcome_wait = Box::pin(host.thread_wait(&caller, args));
    assert!(futures_util::poll!(&mut outcome_wait).is_pending());
    assert_eq!(
        host.test_promote_inflight_waits(
            &parent,
            &caller.run_id,
            goat2_contracts::InputId::new("followup")
        ),
        2
    );
    let SurfaceResult::Ok { value, .. } = wait.await else {
        panic!("wait failed")
    };
    assert_eq!(value["wakesOnCompletion"], true);
    host.append(
        &target,
        vec![goat2_contracts::LogEvent::RunFinished(
            goat2_contracts::RunFinished {
                run_id: run,
                outcome: goat2_contracts::RunOutcome::Completed,
                reason: None,
                stopped_by: None,
                token_usage: None,
                model_unavailable: None,
            },
        )],
    )
    .unwrap();
    let next = async {
        loop {
            if let Ok(crate::api::ThreadLive::Line(line)) = live.recv().await
                && let goat2_contracts::LogEvent::InputAccepted(input) = &line.event
                && input.text.contains(target.as_str())
            {
                break;
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(2), next)
        .await
        .expect("completion wake");
    let SurfaceResult::Ok { value, .. } = outcome_wait.await else {
        panic!("outcome wait failed")
    };
    assert_eq!(value["wakesOnCompletion"], true);
    let duplicate = tokio::time::timeout(Duration::from_millis(400), async {
        loop {
            if let Ok(crate::api::ThreadLive::Line(line)) = live.recv().await
                && let goat2_contracts::LogEvent::InputAccepted(input) = &line.event
                && input.text.contains(target.as_str())
            {
                break;
            }
        }
    })
    .await;
    assert!(duplicate.is_err(), "local launch woke the caller twice");
    host.shutdown().await;
}

#[tokio::test]
async fn thread_wait_remote_promotes_without_stopping_remote_thread() {
    promoted_remote_close_case(false, false).await;
}

/// Sender and receiver: a valid fence goes out with the launch and the receiver runs it; a stale
/// fence (a sender that still believes its permit, as a delayed dispatch would) is refused by
/// the receiver's own quorum check before any thread exists; a fresh check after the keeper
/// renews runs again; a person's thread carries no fence and is unchanged.
#[tokio::test]
async fn a_pooled_main_bots_dispatch_carries_its_fence_and_the_receiver_checks_it_before_running() {
    let p = pair(true).await;
    let fence = held(&p.sender).unwrap();

    let before = p.receiver_cards();
    let ok = p.sender.thread_launch(&p.bot, launch("valid")).await;
    assert!(matches!(ok, SurfaceResult::Ok { .. }), "{ok:?}");
    assert_eq!(
        p.receiver_cards(),
        before + 1,
        "the launch ran on the receiver"
    );
    let wire = p.seen.lock().unwrap().last().cloned().unwrap();
    assert_eq!(wire["body"]["op"], "launch_thread");
    assert_eq!(wire["brainFence"]["machine"], SENDER);
    assert_eq!(wire["brainFence"]["fence"], fence.fence);
    assert!(
        wire["brainFence"]["botId"]
            .as_str()
            .is_some_and(|b| !b.is_empty())
    );

    // Stale: the sender's own gate reuses a permit it believes good, under a fence the record
    // no longer has. The receiver refuses before anything runs.
    let stale = fence.fence + 1_000;
    set_held(
        &p.sender,
        Some(HeldBrain {
            fence: stale,
            ..fence.clone()
        }),
    );
    set_permit(
        &p.sender,
        &p.bot.thread_id,
        Some(Some(BrainPermit {
            until: Instant::now() + Duration::from_secs(60),
            until_wall_ms: Pair::wall_now() + 60_000,
            fence: stale,
        })),
    );
    let before = p.receiver_cards();
    let refused = p.sender.thread_launch(&p.bot, launch("stale")).await;
    assert_eq!(reason(&refused), Some("brain_fenced"), "{refused:?}");
    assert_eq!(p.receiver_cards(), before, "nothing ran on the receiver");
    let wire = p.seen.lock().unwrap().last().cloned().unwrap();
    assert_eq!(
        wire["brainFence"]["fence"], stale,
        "the receiver saw it and refused it"
    );

    // The keeper renews: a fresh quorum check, the launch runs again.
    p.renew().await;
    let again = p.sender.thread_launch(&p.bot, launch("renewed")).await;
    assert!(matches!(again, SurfaceResult::Ok { .. }), "{again:?}");

    // A person's thread is not gated: no fence on the wire, the launch runs.
    let person = person(&p.sender, p._dirs.0.path().to_str().unwrap());
    let before = p.receiver_cards();
    let plain = p.sender.thread_launch(&person, launch("person")).await;
    assert!(matches!(plain, SurfaceResult::Ok { .. }), "{plain:?}");
    assert_eq!(p.receiver_cards(), before + 1);
    let wire = p.seen.lock().unwrap().last().cloned().unwrap();
    assert!(wire.get("brainFence").is_none(), "{wire}");
    p.shutdown().await;
}

/// The receiver alone: a fence of another machine than the Pen-proved sender, a fence it cannot
/// check (the Pool off here) and a stale fence are refused before anything runs; a request
/// without a fence runs as before.
#[tokio::test]
async fn the_receiver_refuses_a_fence_it_cannot_confirm_before_anything_runs() {
    let p = pair(true).await;
    let fence = held(&p.sender).unwrap();
    let request = |n: &str, brain: Option<PeerBrainFence>| PeerRpcRequest {
        req_id: format!("rpc-{n}"),
        body: PeerRpcBody::LaunchThread {
            caller_thread_id: p.bot.thread_id.clone(),
            caller_runtime_mode: goat2_contracts::RuntimeMode::FullAccess,
            correlation_id: format!("corr-{n}"),
            work_kind: RemoteWorkKind::Launch,
            title: format!("direct {n}"),
            project_id: None,
            cwd: None,
            scratch: Some(true),
            model_selection: Some(goat2_contracts::ModelSelection {
                instance_id: "codex".into(),
                model: "gpt-6.1-terra".into(),
                options: None,
            }),
            fallback_model_selection: None,
            runtime_mode: Some(goat2_contracts::RuntimeMode::FullAccess),
            interaction_mode: None,
            workspace_strategy: None,
            message: None,
            notify_on_completion: false,
            report_delivery: ReportDeliveryMode::None,
            client_request_id: None,
            caller_thread_title: None,
            launched_by: None,
            bot_work_kind: None,
            grant: None,
            attachments: Vec::new(),
        },
        brain_fence: brain,
    };
    let claim = |machine: &str, fence: u64| {
        Some(PeerBrainFence {
            bot_id: "goat".into(),
            machine: machine.into(),
            fence,
        })
    };
    let from_sender = Peer {
        node_id: SENDER.into(),
        name: SENDER.into(),
    };
    let error_reason = |r: &PeerRpcResponse| r.error.as_ref().map(|e| e.reason.clone());
    let before = p.receiver_cards();

    let mismatch = handle_peer_rpc(
        &p.receiver,
        &from_sender,
        request("x", claim("m-other", fence.fence)),
    )
    .await;
    assert_eq!(
        error_reason(&mismatch).as_deref(),
        Some("brain_fence_mismatch")
    );
    let stale = handle_peer_rpc(
        &p.receiver,
        &from_sender,
        request("s", claim(SENDER, fence.fence + 7)),
    )
    .await;
    assert_eq!(error_reason(&stale).as_deref(), Some("brain_fenced"));
    assert!(!stale.error.as_ref().unwrap().retryable);
    p.receiver
        .bot_services()
        .pool_on
        .store(false, std::sync::atomic::Ordering::Relaxed);
    let off = handle_peer_rpc(
        &p.receiver,
        &from_sender,
        request("o", claim(SENDER, fence.fence)),
    )
    .await;
    assert_eq!(error_reason(&off).as_deref(), Some("brain_unverified"));
    assert_eq!(p.receiver_cards(), before, "no refused request ran");

    p.receiver
        .bot_services()
        .pool_on
        .store(true, std::sync::atomic::Ordering::Relaxed);
    let live = handle_peer_rpc(
        &p.receiver,
        &from_sender,
        request("l", claim(SENDER, fence.fence)),
    )
    .await;
    assert!(live.ok, "{live:?}");
    let plain = handle_peer_rpc(&p.receiver, &from_sender, request("p", None)).await;
    assert!(plain.ok, "{plain:?}");
    assert_eq!(p.receiver_cards(), before + 2);
    p.shutdown().await;
}

/// Fail closed on the sender: a peer that does not advertise remote_dispatch.brain_fence/1 gets
/// nothing from the Pool's main bot (a person's thread still dispatches there); a main bot that no
/// longer holds the brain sends nothing; an agent write on a stream nobody stamped is refused
/// unsent.
#[tokio::test]
async fn the_pooled_main_bot_sends_nothing_it_cannot_fence() {
    let p = pair(false).await;
    let refused = p.sender.thread_launch(&p.bot, launch("old peer")).await;
    assert_eq!(
        reason(&refused),
        Some("brain_fence_unsupported"),
        "{refused:?}"
    );
    assert!(
        p.seen.lock().unwrap().is_empty(),
        "nothing reached the old peer"
    );
    let person = person(&p.sender, p._dirs.0.path().to_str().unwrap());
    let plain = p.sender.thread_launch(&person, launch("person")).await;
    assert!(matches!(plain, SurfaceResult::Ok { .. }), "{plain:?}");
    assert_eq!(p.seen.lock().unwrap().len(), 1);

    // No brain held (another machine took it, or none was granted): refused before dialing.
    set_held(&p.sender, None);
    set_permit(&p.sender, &p.bot.thread_id, None);
    let fenced = p.sender.thread_launch(&p.bot, launch("not holder")).await;
    assert_eq!(reason(&fenced), Some("brain_fenced"), "{fenced:?}");
    assert_eq!(p.seen.lock().unwrap().len(), 1);

    // A dispatch path that skipped the stamp: refused before the frame is written.
    let mut client = open_and_handshake_peer_rpc(p.sender.remote_dispatch_service(), RECEIVER)
        .await
        .unwrap();
    let deadline = client.deadline;
    let body = PeerRpcBody::StopThread {
        caller_thread_id: p.bot.thread_id.clone(),
        thread_id: ThreadId::new("thr_any"),
        caller_runtime_mode: None,
    };
    let unstamped = rpc_round_trip(&mut client, body, deadline).await;
    let Err(error) = unstamped else {
        panic!("an unstamped agent write must not be sent: {unstamped:?}");
    };
    assert_eq!(reason(&error), Some("unfenced_dispatch"));
    assert_eq!(p.seen.lock().unwrap().len(), 1, "the frame never left");
    p.shutdown().await;
}

/// Fresh review P1: the receiver runs a fenced request inside the deadline of its own
/// confirmation, across waits and the task a keyed launch spawns: a launch that reaches its
/// effect after that deadline (this machine stalled or slept after confirming) creates nothing,
/// keyed or not; within it, the same launch runs.
#[tokio::test]
async fn a_receiver_write_after_its_confirmation_ran_out_creates_nothing() {
    use goat2_host_ports::brain_deadline::{BrainDeadline, CALL_BRAIN_DEADLINE, wall_now_ms};
    let p = pair(true).await;
    let launch = |n: &str, key: Option<&str>| PeerRpcBody::LaunchThread {
        caller_thread_id: p.bot.thread_id.clone(),
        caller_runtime_mode: goat2_contracts::RuntimeMode::FullAccess,
        correlation_id: format!("corr-late-{n}"),
        work_kind: RemoteWorkKind::Launch,
        title: format!("late {n}"),
        project_id: None,
        cwd: None,
        scratch: Some(true),
        model_selection: Some(goat2_contracts::ModelSelection {
            instance_id: "codex".into(),
            model: "gpt-6.1-terra".into(),
            options: None,
        }),
        fallback_model_selection: None,
        runtime_mode: Some(goat2_contracts::RuntimeMode::FullAccess),
        interaction_mode: None,
        workspace_strategy: None,
        message: None,
        notify_on_completion: false,
        report_delivery: ReportDeliveryMode::None,
        client_request_id: key.map(str::to_owned),
        caller_thread_title: None,
        launched_by: None,
        bot_work_kind: None,
        grant: None,
        attachments: Vec::new(),
    };
    let from_sender = Peer {
        node_id: SENDER.into(),
        name: SENDER.into(),
    };
    let passed = BrainDeadline {
        until: Instant::now() + Duration::from_secs(60),
        until_wall_ms: wall_now_ms() - 1,
    };
    let before = p.receiver_cards();
    for (n, key) in [("plain", None), ("keyed", Some("late-key"))] {
        let reply = CALL_BRAIN_DEADLINE
            .scope(
                passed,
                handle_peer_rpc_body(
                    &p.receiver,
                    &from_sender,
                    format!("rpc-{n}"),
                    launch(n, key),
                    None,
                ),
            )
            .await;
        assert_eq!(
            reply.error.as_ref().map(|e| e.reason.as_str()),
            Some("brain_fenced"),
            "{n}: {reply:?}"
        );
    }
    assert_eq!(p.receiver_cards(), before, "no thread was created");
    let open = BrainDeadline {
        until: Instant::now() + Duration::from_secs(60),
        until_wall_ms: wall_now_ms() + 60_000,
    };
    let reply = CALL_BRAIN_DEADLINE
        .scope(
            open,
            handle_peer_rpc_body(
                &p.receiver,
                &from_sender,
                "rpc-open".into(),
                launch("open", Some("open-key")),
                None,
            ),
        )
        .await;
    assert!(reply.ok, "{reply:?}");
    assert_eq!(p.receiver_cards(), before + 1);
    p.shutdown().await;
}

/// Desk A train 41b: a remote thread.resend of the Pool's main bot (it resends or drops the held
/// input of a thread on the peer) carries the bot's brain fence, and a peer that cannot check
/// fences gets nothing.
#[tokio::test]
async fn a_pooled_main_bots_remote_resend_carries_its_fence() {
    let args = |key: &str| crate::api::ThreadResendArgs {
        thread_id: ThreadId::new("thr_on_receiver"),
        host: Some(RECEIVER.into()),
        choice: goat2_host_api::ResendChoice::Resend,
        client_request_id: key.into(),
    };
    let p = pair(true).await;
    let fence = held(&p.sender).unwrap();
    // The receiver confirms the fence, then answers for the thread (unknown there): only the
    // frame on the wire matters here.
    let _ = thread_resend_remote(&p.sender, &p.bot, RECEIVER, args("resend-1")).await;
    let wire = p
        .seen
        .lock()
        .unwrap()
        .last()
        .cloned()
        .expect("the resend was sent");
    assert_eq!(wire["body"]["op"], "resend_thread");
    assert_eq!(wire["brainFence"]["machine"], SENDER);
    assert_eq!(wire["brainFence"]["fence"], fence.fence);
    p.shutdown().await;

    let q = pair(false).await;
    let refused = thread_resend_remote(&q.sender, &q.bot, RECEIVER, args("resend-2")).await;
    assert_eq!(
        reason(&refused),
        Some("brain_fence_unsupported"),
        "{refused:?}"
    );
    assert!(
        q.seen.lock().unwrap().is_empty(),
        "nothing reached the peer"
    );
    q.shutdown().await;
}
