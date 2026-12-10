use super::*;

/// Review R1 P1: a live answer that reaches the machine after the time it allows confirms
/// nothing, on the holder's own gate and on a receiver's check: by then another machine may hold
/// the brain. The same answer on time confirms.
#[tokio::test]
async fn a_live_answer_that_arrives_after_its_permit_confirms_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let host = open_host(dir.path()).await;
    let shared = main_on_a();
    let link = Link::new(&shared);
    tick(&host, &link, &desktop("m-a", 1), T0).await.unwrap();
    let lease = shared.lease();
    // Live with 2 s past the margin: the permit lasts 2 s from the ask (room for a loaded
    // machine on time; the late answer comes 2.5 s after the ask).
    shared.now.store(
        lease.expires_at_ms - BRAIN_CHECK_MARGIN_MS - 2_000,
        Ordering::SeqCst,
    );
    let claim = PeerBrainFence {
        bot_id: "goat".into(),
        machine: "m-a".into(),
        fence: lease.fence,
    };
    let on_time = Slow {
        inner: &link,
        delay: Duration::ZERO,
    };
    assert!(gate(&host, &on_time, "m-a").await.is_ok());
    assert_eq!(
        verify_fence_with(Some(&on_time), true, "m-a", &claim)
            .await
            .map(|_| ()),
        Ok(())
    );
    let late = Slow {
        inner: &link,
        delay: Duration::from_millis(2_500),
    };
    assert_eq!(gate(&host, &late, "m-a").await, Err(BrainRefusal::Expired));
    assert!(matches!(
        verify_fence_with(Some(&late), true, "m-a", &claim).await,
        Err(PeerFenceRefusal::Unverified(_))
    ));
    host.shutdown().await;
}

/// Review R1/R2 P1: a write after a wait (a screen cell, a terminal write) runs under the absolute
/// end of the permit its gate confirmed: the permit itself while it is good; nothing when not
/// gated; refused once it is gone.
#[tokio::test]
async fn a_gated_write_gets_the_permit_its_gate_confirmed_as_its_deadline() {
    let dir = tempfile::tempdir().unwrap();
    let host = open_host(dir.path()).await;
    let main = host
        .bots_snapshot()
        .into_iter()
        .find(|b| b.role == BotRole::Main)
        .unwrap();
    let thread = main.session_thread_id.clone();
    let permit = BrainPermit {
        until: Instant::now() + Duration::from_secs(4),
        until_wall_ms: now_ms() + 2_000,
        fence: 7,
    };
    set_permit(&host, &thread, Some(Some(permit)));
    // The Pool off: not gated.
    assert_eq!(output_permit(&host, &thread), Ok(None));
    host.bot_services().pool_on.store(true, Ordering::Relaxed);
    assert_eq!(output_permit(&host, &thread), Ok(Some(permit)));
    set_permit(&host, &thread, Some(None));
    assert_eq!(output_permit(&host, &thread), Ok(None));
    set_permit(
        &host,
        &thread,
        Some(Some(BrainPermit {
            until_wall_ms: now_ms() - 1,
            ..permit
        })),
    );
    assert_eq!(output_permit(&host, &thread), Err(BrainRefusal::Expired));
    set_permit(&host, &thread, None);
    assert!(matches!(
        output_permit(&host, &thread),
        Err(BrainRefusal::Unconfirmed(_))
    ));
    assert_eq!(output_permit(&host, &ThreadId::new("thr_other")), Ok(None));

    // A handler that waited past its call's deadline is refused right before its write.
    use goat2_host_ports::brain_deadline::{BrainDeadline, CALL_BRAIN_DEADLINE};
    assert!(call_deadline_refusal().is_none(), "not gated: no deadline");
    let open = BrainDeadline {
        until: Instant::now() + Duration::from_secs(60),
        until_wall_ms: now_ms() + 60_000,
    };
    CALL_BRAIN_DEADLINE
        .scope(open, async { assert!(call_deadline_refusal().is_none()) })
        .await;
    let passed = BrainDeadline {
        until_wall_ms: now_ms() - 1,
        ..open
    };
    CALL_BRAIN_DEADLINE
        .scope(passed, async {
            let refused = call_deadline_refusal().expect("refused");
            assert!(
                matches!(&refused, crate::api::SurfaceResult::Error { error } if error.reason == "brain_fenced"),
                "{refused:?}"
            );
        })
        .await;
    host.shutdown().await;
}

/// C4 fresh review R2 P1: a thread write sent inside an MCP call of the Pool's main bot carries the
/// call's brain deadline to the thread's actor: taken after it, the write is refused as fenced
/// (nothing done); taken within it, the write runs.
#[tokio::test]
async fn a_thread_takes_a_fenced_write_only_before_its_deadline() {
    use crate::core::actor::Msg;
    use goat2_host_ports::brain_deadline::{BrainDeadline, CALL_BRAIN_DEADLINE};
    let dir = tempfile::tempdir().unwrap();
    let host = open_host(dir.path()).await;
    let main = host
        .bots_snapshot()
        .into_iter()
        .find(|b| b.role == BotRole::Main)
        .unwrap();
    let thread = main.session_thread_id.clone();
    let stop = || {
        crate::core::commands::ask(&host, &thread, |tx| Msg::Stop {
            hold: false,
            reply: Some(tx),
        })
    };
    let passed = BrainDeadline {
        until: Instant::now() + Duration::from_secs(60),
        until_wall_ms: now_ms() - 1,
    };
    let refused = CALL_BRAIN_DEADLINE.scope(passed, stop()).await;
    assert!(
        matches!(&refused, Err(r) if r.code == crate::api::Reason::BrainFenced),
        "{refused:?}"
    );
    let open = BrainDeadline {
        until: Instant::now() + Duration::from_secs(60),
        until_wall_ms: now_ms() + 60_000,
    };
    let done = CALL_BRAIN_DEADLINE.scope(open, stop()).await;
    assert!(done.is_ok(), "{done:?}");
    // Not gated: unchanged.
    assert!(stop().await.is_ok());
    host.shutdown().await;
}

/// C4 Desk A light check P1/P2: a fenced stop, interrupt or task cancel of the Pool's main bot
/// that waits on the thread's fence until after its brain deadline does nothing and answers
/// fenced (the run keeps running, its screen cell is not cancelled), and leaves nothing behind:
/// a later stop cascade and a later stop outside a gated call still stop the run.
#[tokio::test]
async fn a_fenced_stop_that_waits_past_its_deadline_on_the_thread_fence_does_nothing() {
    use crate::core::actor::Msg;
    use goat2_host_ports::brain_deadline::{BrainDeadline, CALL_BRAIN_DEADLINE};
    let dir = tempfile::tempdir().unwrap();
    let host = open_host_with(
        dir.path(),
        crate::engine::fake::FakeScript {
            auto_finish: false,
            ..Default::default()
        },
    )
    .await;
    let (thread, run) = running_main_bot(&host).await;
    for op in ["stop", "interrupt", "cancel"] {
        // The thread fence is held (a write committing) until after the deadline.
        let guard = host.fence_lock(&thread).lock_owned().await;
        let soon = BrainDeadline {
            until: Instant::now() + Duration::from_millis(300),
            until_wall_ms: now_ms() + 60_000,
        };
        let (h, t) = (host.clone(), thread.clone());
        let sent = tokio::spawn(CALL_BRAIN_DEADLINE.scope(soon, async move {
            match op {
                "stop" => crate::core::commands::ask(&h, &t, |tx| Msg::Stop {
                    hold: false,
                    reply: Some(tx),
                })
                .await
                .map(|_| ()),
                "interrupt" => crate::core::commands::ask(&h, &t, |tx| Msg::Interrupt {
                    run_id: None,
                    hold: false,
                    reason: None,
                    stopped_by: None,
                    cascade: false,
                    reply: tx,
                })
                .await
                .map(|_| ()),
                _ => crate::core::commands::ask(&h, &t, |tx| Msg::CancelTask {
                    reason: None,
                    stopped_by: None,
                    hold: false,
                    reply: tx,
                })
                .await
                .map(|_| ()),
            }
        }));
        tokio::time::sleep(Duration::from_millis(600)).await;
        drop(guard);
        let answer = sent.await.unwrap();
        assert!(
            matches!(&answer, Err(r) if r.code == crate::api::Reason::BrainFenced),
            "{op}: {answer:?}"
        );
        let rt = host.runtime_of(&thread).unwrap();
        assert_eq!(
            rt.active_run.as_ref(),
            Some(&run),
            "{op}: the run keeps running"
        );
        assert!(!rt.stopping, "{op}: nothing marked it stopping");
    }
    // Nothing left behind: a later cascade (no reply) and stop (outside a gated call) stop it.
    assert!(host.send(&thread, Msg::StopCascade { hold: false }));
    eventually("the cascade stopped the run", async || {
        host.runtime_of(&thread)
            .is_some_and(|rt| rt.stopping || rt.active_run.as_ref() != Some(&run))
    })
    .await;
    host.shutdown().await;
}

/// C4 Desk A light check P2: a cleanup's session stop sent inside a gated call past its brain
/// deadline is refused (the actor drops it, the caller hears not stopped); outside one it stops.
#[tokio::test]
async fn a_cleanup_session_stop_past_its_brain_deadline_is_refused() {
    use goat2_host_ports::brain_deadline::{BrainDeadline, CALL_BRAIN_DEADLINE};
    let dir = tempfile::tempdir().unwrap();
    let host = open_host(dir.path()).await;
    let main = host
        .bots_snapshot()
        .into_iter()
        .find(|b| b.role == BotRole::Main)
        .unwrap();
    let thread = main.session_thread_id.clone();
    assert!(host.test_actor_exists(&thread), "the thread's actor runs");
    let passed = BrainDeadline {
        until: Instant::now() + Duration::from_secs(60),
        until_wall_ms: now_ms() - 1,
    };
    let refused = CALL_BRAIN_DEADLINE
        .scope(
            passed,
            host.test_stop_idle_session_for_workspace_generation(&thread, None),
        )
        .await;
    assert_eq!(refused, Err(()));
    assert_eq!(
        host.test_stop_idle_session_for_workspace_generation(&thread, None)
            .await,
        Ok(())
    );
    host.shutdown().await;
}
