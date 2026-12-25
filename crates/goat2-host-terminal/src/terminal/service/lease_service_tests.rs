use std::sync::Arc;
use std::time::Duration;

use serde_json::json;

use super::super::fake_core::{FakeCore, record};
use super::super::lease::{
    AcquireTypingLease, InputAck, InputRejected, LeaseAcquireResult, LeaseChangeReason,
    LeaseReleaseResult, LeaseTakeoverResult, ManualLeaseClock, PaneInput, REASON_NOT_LEASE_HOLDER,
    REASON_SEQ_GAP, ReleaseLease, TakeoverLease, WriteOutcome,
};
use super::super::osc7501::{BlockedKind, NativeAgentStatus, ProgramStateKind, ProgramStateSource};
use super::*;

async fn next_event(rx: &mut broadcast::Receiver<TerminalEvent>) -> TerminalEvent {
    tokio::time::timeout(Duration::from_secs(2), rx.recv())
        .await
        .expect("timed out waiting for TerminalEvent")
        .expect("broadcast channel closed")
}

async fn build_service_with_pane() -> (FakeCore, TerminalService, Arc<ManualLeaseClock>, String) {
    let data_dir = tempfile::tempdir().unwrap();
    let data_path = data_dir.keep();
    let labels = json!({
        LABEL_DATA: data_path.display().to_string(),
        LABEL_THREAD: "thr_lease_1"
    });
    let core = FakeCore::start(vec![record("t1", labels, "live")]).await;
    let clock = Arc::new(ManualLeaseClock::new(1_000));
    let mut service = TerminalService::new(TerminalConfig {
        data_dir: data_path,
        socket: core.socket.clone(),
        hc_program: None,
        history_lines: 500,
        history_bytes: 64 * 1024,
    });
    service.set_lease_clock(clock.clone());
    service.set_lease_epoch_seed(100);
    (core, service, clock, "t1".to_string())
}

#[tokio::test]
async fn service_enforces_h45_lease_ledger_dedup_takeover_and_fail_closed_unleased_writes() {
    let (core, service, clock, addr) = build_service_with_pane().await;
    let mut sub = service.subscribe(&addr, None, 4096, 80, 24).await.unwrap();
    assert_eq!(sub.lease.holder_client_id, None);
    assert_eq!(sub.lease.lease_epoch, 100);

    // Acquire lease for client-a -> broadcasts LeaseHolderChanged.
    let grant_a = match service
        .acquire_typing_lease(
            &addr,
            AcquireTypingLease {
                client_id: "client-a".into(),
                ttl_ms: 5_000,
                lease_token: None,
            },
        )
        .await
        .unwrap()
    {
        LeaseAcquireResult::Granted { grant, .. } => grant,
        other => panic!("expected Granted, got {other:?}"),
    };
    assert_eq!(grant_a.lease_epoch, 101);
    assert_eq!(
        sub.attach.lease().holder_client_id.as_deref(),
        Some("client-a")
    );

    let ev = next_event(&mut sub.events).await;
    assert!(matches!(
        ev,
        TerminalEvent::LeaseHolderChanged(ref ch)
            if ch.holder_client_id.as_deref() == Some("client-a")
                && ch.lease_epoch == 101
                && ch.reason == LeaseChangeReason::Acquired
    ));

    // Unleased legacy write & write_for_mcp fail closed while a typing lease is active!
    assert!(matches!(
        service.write(&addr, b"bypass\n").await,
        Err(TerminalError::NotLeaseHolder { ref address, ref holder })
            if address == &addr && holder.as_deref() == Some("client-a")
    ));
    assert!(matches!(
        service.write_for_mcp(&addr, b"bypass\n", 80, 24).await,
        Err(TerminalError::NotLeaseHolder { ref address, ref holder })
            if address == &addr && holder.as_deref() == Some("client-a")
    ));

    // Non-holder leased write rejected with InputRejected { reason: "not_lease_holder", holder }.
    let rejected = service
        .write_leased(
            &addr,
            PaneInput {
                client_id: "client-b".into(),
                lease_epoch: grant_a.lease_epoch,
                lease_token: grant_a.lease_token.clone(),
                input_seq: 1,
                bytes: b"nope\n".to_vec(),
            },
        )
        .await
        .unwrap();
    assert_eq!(
        rejected,
        WriteOutcome::Rejected(InputRejected {
            reason: REASON_NOT_LEASE_HOLDER.into(),
            holder: Some("client-a".into()),
            current_epoch: 101,
            input_seq: 1,
        })
    );

    // Valid leased write seq=1 succeeds and reaches FakeCore exactly once.
    let seq1 = PaneInput {
        client_id: "client-a".into(),
        lease_epoch: grant_a.lease_epoch,
        lease_token: grant_a.lease_token.clone(),
        input_seq: 1,
        bytes: b"hello".to_vec(),
    };
    let ack1 = service.write_leased(&addr, seq1.clone()).await.unwrap();
    assert_eq!(
        ack1,
        WriteOutcome::Acked {
            ack: InputAck {
                epoch: 101,
                acked_seq: 1,
            },
            deduplicated: false,
        }
    );

    // Wait for FakeCore to echo "echo:hello" confirming it landed once.
    let mut got_echo = false;
    while let Ok(ev) = tokio::time::timeout(Duration::from_secs(2), sub.events.recv()).await {
        if let Ok(TerminalEvent::Output { data, .. }) = ev
            && data.as_slice() == b"echo:hello"
        {
            got_echo = true;
            break;
        }
    }
    assert!(got_echo, "expected FakeCore to echo the leased write");

    // Resending seq=1 is idempotently deduplicated and MUST NOT send a second frame to FakeCore.
    let log_before = core.log().len();
    let dedup = service.write_leased(&addr, seq1).await.unwrap();
    assert_eq!(
        dedup,
        WriteOutcome::Acked {
            ack: InputAck {
                epoch: 101,
                acked_seq: 1,
            },
            deduplicated: true,
        }
    );
    assert_eq!(core.log().len(), log_before);

    // Sequence gap (seq=3 skipping seq=2) is rejected with seq_gap.
    let gap = service
        .write_leased(
            &addr,
            PaneInput {
                client_id: "client-a".into(),
                lease_epoch: grant_a.lease_epoch,
                lease_token: grant_a.lease_token.clone(),
                input_seq: 3,
                bytes: b"gap".to_vec(),
            },
        )
        .await
        .unwrap();
    assert!(matches!(
        gap,
        WriteOutcome::Rejected(InputRejected { ref reason, .. }) if reason == REASON_SEQ_GAP
    ));

    // Audited takeover by client-b bumps epoch to 102 and records audit trail.
    let grant_b = match service
        .takeover_typing_lease(
            &addr,
            TakeoverLease {
                client_id: "client-b".into(),
                ttl_ms: 4_000,
                reason: "handoff to reviewer".into(),
                actor: Some("reviewer".into()),
            },
        )
        .await
        .unwrap()
    {
        LeaseTakeoverResult::TakenOver { grant, .. } => grant,
        other => panic!("expected TakenOver, got {other:?}"),
    };
    assert_eq!(grant_b.lease_epoch, 102);
    assert_eq!(service.lease_takeover_audits(&addr).unwrap().len(), 1);

    // Client-a's stale epoch write is rejected.
    let stale = service
        .write_leased(
            &addr,
            PaneInput {
                client_id: "client-a".into(),
                lease_epoch: grant_a.lease_epoch,
                lease_token: grant_a.lease_token,
                input_seq: 2,
                bytes: b"stale".to_vec(),
            },
        )
        .await
        .unwrap();
    assert_eq!(
        stale,
        WriteOutcome::Rejected(InputRejected {
            reason: REASON_NOT_LEASE_HOLDER.into(),
            holder: Some("client-b".into()),
            current_epoch: 102,
            input_seq: 2,
        })
    );

    // Advance manual clock past client-b's TTL -> lease expires and unleased write works again.
    clock.advance_ms(4_000);
    let snap = service.lease_snapshot(&addr).unwrap();
    assert_eq!(snap.holder_client_id, None);
    assert!(service.write(&addr, b"after-expiry").await.is_ok());

    // Release on already-expired lease returns NotHolder.
    assert!(matches!(
        service
            .release_typing_lease(
                &addr,
                ReleaseLease {
                    client_id: "client-b".into(),
                    lease_epoch: grant_b.lease_epoch,
                    lease_token: grant_b.lease_token,
                },
            )
            .await
            .unwrap(),
        LeaseReleaseResult::NotHolder { .. }
    ));

    // Closing the terminal cleans up Registry::controls cleanly.
    service.close(&addr).await.unwrap();
    assert!(
        !service
            .registry
            .lock()
            .unwrap()
            .controls
            .contains_key(&addr)
    );
}

#[tokio::test]
async fn service_streams_osc7501_133a_hc_status_and_native_agent_precedence() {
    let (core, service, _clock, addr) = build_service_with_pane().await;
    let mut sub = service.subscribe(&addr, None, 4096, 80, 24).await.unwrap();
    assert_eq!(sub.program_state, None);

    // Stream chunk-split OSC 7501 JSON sequence through FakeCore output -> pump parses & emits ProgramStateChanged.
    let chunk1 = b"normal output \x1b]7501;{\"state\":\"blocked\",";
    let chunk2 = b"\"blockedKind\":\"question\",\"title\":\"Confirm\",\"revision\":1}\x07done";
    core.emit(&addr, chunk1);
    core.emit(&addr, chunk2);

    let state_ev = loop {
        if let TerminalEvent::ProgramStateChanged { state } = next_event(&mut sub.events).await {
            break state;
        }
    };
    let eff = state_ev.expect("expected active OSC 7501 program state");
    assert_eq!(eff.source, ProgramStateSource::Osc7501);
    assert_eq!(eff.state, ProgramStateKind::Blocked);
    assert_eq!(eff.blocked_kind, Some(BlockedKind::Question));
    assert_eq!(eff.title.as_deref(), Some("Confirm"));
    assert_eq!(sub.attach.program_state(), Some(eff.clone()));

    // Set explicit native agent status -> overrides OSC 7501 and emits ProgramStateChanged.
    let native = service
        .set_native_agent_status(
            &addr,
            Some(NativeAgentStatus {
                state: ProgramStateKind::Working,
                blocked_kind: None,
                title: Some("Native Agent".into()),
                message: Some("Running tool".into()),
            }),
        )
        .unwrap()
        .unwrap();
    assert_eq!(native.source, ProgramStateSource::NativeAgent);
    assert_eq!(native.state, ProgramStateKind::Working);
    let native_ev = loop {
        if let TerminalEvent::ProgramStateChanged { state } = next_event(&mut sub.events).await {
            break state;
        }
    };
    assert_eq!(native_ev, Some(native));

    // Incoming OSC 7501 update yields while native agent status is active.
    core.emit(&addr, b"\x1b]7501;state=done;msg=Finished;rev=2\x07");
    // Wait for output to pass through pump.
    loop {
        if let TerminalEvent::Output { data, .. } = next_event(&mut sub.events).await
            && data.windows(10).any(|w| w == b"state=done")
        {
            break;
        }
    }
    assert_eq!(
        service
            .effective_program_state(&addr)
            .unwrap()
            .unwrap()
            .source,
        ProgramStateSource::NativeAgent
    );

    // Clearing native agent status restores the OSC 7501 rev=2 "done" record and emits event.
    let restored = service
        .set_native_agent_status(&addr, None)
        .unwrap()
        .unwrap();
    assert_eq!(restored.source, ProgramStateSource::Osc7501);
    assert_eq!(restored.state, ProgramStateKind::Done);
    assert_eq!(restored.message.as_deref(), Some("Finished"));
    let restored_ev = loop {
        if let TerminalEvent::ProgramStateChanged { state } = next_event(&mut sub.events).await {
            break state;
        }
    };
    assert_eq!(restored_ev, Some(restored));

    // OSC 133;A prompt marker expires the OSC 7501 state.
    core.emit(&addr, b"\x1b]133;A\x07$ ");
    let expired = loop {
        if let TerminalEvent::ProgramStateChanged { state } = next_event(&mut sub.events).await {
            break state;
        }
    };
    assert_eq!(expired, None);
    assert_eq!(service.effective_program_state(&addr).unwrap(), None);

    // herdr-core `status` event via watch_labels is also ingested and sanitized at the host boundary.
    core.emit_status_event(
        &addr,
        json!({
            "status": {
                "state": "blocked",
                "kind": "auth",
                "progress": 25,
                "msg": "Login\u{202E}\u{0000} required"
            }
        }),
    );
    let hc_state = loop {
        if let TerminalEvent::ProgramStateChanged { state } = next_event(&mut sub.events).await {
            break state;
        }
    }
    .expect("expected sanitized herdr-core status state");
    assert_eq!(hc_state.state, ProgramStateKind::Blocked);
    assert_eq!(hc_state.blocked_kind, Some(BlockedKind::Auth));
    assert_eq!(hc_state.progress, Some(25));
    assert_eq!(hc_state.message.as_deref(), Some("Login required"));
}

/// Lets every spawned task run until it parks (current-thread runtime).
async fn settle() {
    for _ in 0..64 {
        tokio::task::yield_now().await;
    }
}

/// Waits (bounded by [next_event]) until the fake core echoes `bytes`, proving they reached it.
async fn echoed(events: &mut broadcast::Receiver<TerminalEvent>, bytes: &[u8]) {
    let want = [b"echo:".as_slice(), bytes].concat();
    loop {
        if let TerminalEvent::Output { data, .. } = next_event(events).await
            && data.as_slice() == want.as_slice()
        {
            return;
        }
    }
}

#[tokio::test]
async fn writes_and_lease_changes_take_turns_on_the_pane_write_gate() {
    let (core, service, _clock, addr) = build_service_with_pane().await;
    let mut sub = service.subscribe(&addr, None, 4096, 80, 24).await.unwrap();
    let service = Arc::new(service);
    let gate = service
        .registered(&addr)
        .unwrap()
        .control
        .input_order
        .clone();
    let takeover = |client_id: &str| {
        let (service, addr) = (service.clone(), addr.clone());
        let req = TakeoverLease {
            client_id: client_id.into(),
            ttl_ms: 60_000,
            reason: "handoff".into(),
            actor: None,
        };
        tokio::spawn(async move { service.takeover_typing_lease(&addr, req).await })
    };
    let write = |bytes: &'static [u8]| {
        let (service, addr) = (service.clone(), addr.clone());
        tokio::spawn(async move { service.write(&addr, bytes).await })
    };

    // An unleased write that queued first is written before a takeover is granted.
    let held = gate.clone().lock_owned().await;
    let first = write(b"first");
    settle().await;
    let take_b = takeover("client-b");
    settle().await;
    assert!(
        !first.is_finished(),
        "an unleased write waits for the pane's write gate"
    );
    assert!(
        !take_b.is_finished(),
        "a takeover waits for the pane's write gate"
    );
    drop(held);
    first.await.unwrap().unwrap();
    let grant_b = match take_b.await.unwrap().unwrap() {
        LeaseTakeoverResult::TakenOver { grant, .. } => grant,
        other => panic!("expected TakenOver, got {other:?}"),
    };
    echoed(&mut sub.events, b"first").await;

    // A leased write queued before another takeover is written and acked under its own epoch.
    let held = gate.clone().lock_owned().await;
    let leased = {
        let (service, addr) = (service.clone(), addr.clone());
        let input = PaneInput {
            client_id: "client-b".into(),
            lease_epoch: grant_b.lease_epoch,
            lease_token: grant_b.lease_token.clone(),
            input_seq: 1,
            bytes: b"second".to_vec(),
        };
        tokio::spawn(async move { service.write_leased(&addr, input).await })
    };
    settle().await;
    let take_c = takeover("client-c");
    settle().await;
    assert!(!leased.is_finished() && !take_c.is_finished());
    drop(held);
    assert_eq!(
        leased.await.unwrap().unwrap(),
        WriteOutcome::Acked {
            ack: InputAck {
                epoch: grant_b.lease_epoch,
                acked_seq: 1,
            },
            deduplicated: false,
        }
    );
    let grant_c = match take_c.await.unwrap().unwrap() {
        LeaseTakeoverResult::TakenOver { grant, .. } => grant,
        other => panic!("expected TakenOver, got {other:?}"),
    };
    echoed(&mut sub.events, b"second").await;

    // With the pane free, an unleased write that queued behind an acquire is refused, never
    // reported as written while the guard drops it.
    assert!(matches!(
        service
            .release_typing_lease(
                &addr,
                ReleaseLease {
                    client_id: "client-c".into(),
                    lease_epoch: grant_c.lease_epoch,
                    lease_token: grant_c.lease_token,
                },
            )
            .await
            .unwrap(),
        LeaseReleaseResult::Released(_)
    ));
    let held = gate.clone().lock_owned().await;
    let acquire_d = {
        let (service, addr) = (service.clone(), addr.clone());
        let req = AcquireTypingLease {
            client_id: "client-d".into(),
            ttl_ms: 60_000,
            lease_token: None,
        };
        tokio::spawn(async move { service.acquire_typing_lease(&addr, req).await })
    };
    settle().await;
    let third = write(b"third");
    settle().await;
    assert!(!acquire_d.is_finished() && !third.is_finished());
    drop(held);
    let grant_d = match acquire_d.await.unwrap().unwrap() {
        LeaseAcquireResult::Granted { grant, .. } => grant,
        other => panic!("expected Granted, got {other:?}"),
    };
    assert!(matches!(
        third.await.unwrap(),
        Err(TerminalError::NotLeaseHolder { ref holder, .. }) if holder.as_deref() == Some("client-d")
    ));
    // The core reads its socket in order: once a later input is echoed, a leaked "third" would
    // already be in its log.
    let fourth = PaneInput {
        client_id: "client-d".into(),
        lease_epoch: grant_d.lease_epoch,
        lease_token: grant_d.lease_token,
        input_seq: 1,
        bytes: b"fourth".to_vec(),
    };
    assert!(matches!(
        service.write_leased(&addr, fourth).await.unwrap(),
        WriteOutcome::Acked { .. }
    ));
    echoed(&mut sub.events, b"fourth").await;
    assert!(!core.log().iter().any(|line| line.ends_with("third")));
}

#[tokio::test]
async fn activity_reads_ports_from_the_system_and_resumes_from_the_output() {
    let (core, service, _clock, addr) = build_service_with_pane().await;
    let mut info = service.list("thr_lease_1").await.unwrap().remove(0);
    assert_eq!(info.address, addr);
    info.pid = Some(std::process::id());
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();

    let mut found = service.activity(std::slice::from_ref(&info)).await;
    let first = found.remove(&addr).unwrap();
    if cfg!(any(target_os = "linux", target_os = "macos")) {
        assert!(first.ports.unwrap().contains(&port));
    }
    assert_eq!(first.resume_announced, None, "nobody followed the output");

    let mut sub = service.subscribe(&addr, None, 4096, 80, 24).await.unwrap();
    let mac = "0".repeat(64);
    core.emit(
        &addr,
        format!("\x1b]7577;pid=1:time=1:argv=YQ==:mac={mac}\x07").as_bytes(),
    );
    while !matches!(
        next_event(&mut sub.events).await,
        TerminalEvent::Output { .. }
    ) {}
    let found = service.activity(std::slice::from_ref(&info)).await;
    assert_eq!(found[&addr].resume_announced, Some(true));

    info.live = false;
    let found = service.activity(std::slice::from_ref(&info)).await;
    let ended = TerminalActivity {
        ports: Some(vec![]),
        resume_announced: Some(false),
    };
    assert_eq!(found[&addr], ended);
    info.is_mirror = true;
    assert!(service.activity(&[info]).await.is_empty());
}
