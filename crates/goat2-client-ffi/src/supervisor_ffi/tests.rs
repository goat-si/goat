//! Deterministic tests for the `M1-A` UniFFI [`SupervisorHandle`] facade.

use std::sync::{Arc, Mutex};

use goat2_client_core::contracts::DEFAULT_DRAIN_BATCH_BYTES;

use super::{
    FfiSupervisorChangeSignal, FfiSupervisorCommand, FfiSupervisorConfig,
    FfiSupervisorConnectionKind, FfiSupervisorConnectionStatus, FfiSupervisorDirectAddressHint,
    FfiSupervisorDrainState, FfiSupervisorError, FfiSupervisorEvent, FfiSupervisorHostInput,
    FfiSupervisorHostRole, FfiSupervisorLifecyclePhase, FfiSupervisorListenerError,
    FfiSupervisorPeerReachability, FfiSupervisorRouteCandidate, FfiSupervisorRouteKind,
    FfiSupervisorRoutePreference, FfiSupervisorSocketEventDisposition, SupervisorChangeListener,
    SupervisorHandle,
};

#[derive(Default)]
struct RecordingListener {
    signals: Mutex<Vec<FfiSupervisorChangeSignal>>,
    fail_next: Mutex<bool>,
    panic_next: Mutex<bool>,
}

impl SupervisorChangeListener for RecordingListener {
    fn on_changes_available(
        &self,
        signal: FfiSupervisorChangeSignal,
    ) -> Result<(), FfiSupervisorListenerError> {
        if *self.panic_next.lock().expect("lock") {
            *self.panic_next.lock().expect("lock") = false;
            panic!("foreign callback panic sentinel");
        }
        if *self.fail_next.lock().expect("lock") {
            *self.fail_next.lock().expect("lock") = false;
            return Err(FfiSupervisorListenerError::Failed {
                reason: "closing".into(),
            });
        }
        self.signals.lock().expect("lock").push(signal);
        Ok(())
    }
}

fn sample_host(id: &str) -> FfiSupervisorHostInput {
    FfiSupervisorHostInput {
        environment_id: id.into(),
        display_name: format!("Machine {id}"),
        role: FfiSupervisorHostRole::Linked,
        connection_kind: FfiSupervisorConnectionKind::Pen,
        is_hub: id == "home",
        enabled: true,
        reachability: FfiSupervisorPeerReachability::Reachable,
        server_version: Some("0.2.0".into()),
        drain_state: FfiSupervisorDrainState::Active,
        route_preference: FfiSupervisorRoutePreference::Auto,
        direct_addresses: vec![],
        last_seen_ms: Some(1_000),
    }
}

#[test]
fn supervisor_handle_wakes_once_per_non_empty_cycle_and_rearms_after_drain() {
    let handle = SupervisorHandle::new();
    let listener = Arc::new(RecordingListener::default());
    let sub_id = handle
        .subscribe(Arc::clone(&listener) as Arc<dyn SupervisorChangeListener>)
        .expect("subscribe");

    // Duplicate subscribe is refused cleanly.
    assert_eq!(
        handle.subscribe(Arc::clone(&listener) as Arc<dyn SupervisorChangeListener>),
        Err(FfiSupervisorError::ListenerAlreadySubscribed)
    );

    // Three consecutive mutations produce strictly ONE wake signal!
    handle.upsert_host(sample_host("h1")).expect("h1");
    handle.upsert_host(sample_host("h2")).expect("h2");
    handle.upsert_host(sample_host("h3")).expect("h3");
    assert_eq!(listener.signals.lock().expect("lock").len(), 1);

    // Partial drain (tiny budget) keeps has_more = true and does NOT re-arm yet.
    let batch1 = handle.drain_events(80).expect("batch1");
    assert_eq!(batch1.events.len(), 1);
    assert!(batch1.has_more);

    // Another mutation mid-drain still produces 0 extra wakes for the active cycle.
    handle.upsert_host(sample_host("h4")).expect("h4");
    assert_eq!(listener.signals.lock().expect("lock").len(), 1);

    // Draining with default 64 KiB clears the queue and re-arms the wake.
    let batch2 = handle
        .drain_events(DEFAULT_DRAIN_BATCH_BYTES)
        .expect("batch2");
    assert_eq!(batch2.events.len(), 3);
    assert!(!batch2.has_more);

    // Next mutation starts a fresh non-empty cycle -> fires wake #2.
    handle.upsert_host(sample_host("h5")).expect("h5");
    assert_eq!(listener.signals.lock().expect("lock").len(), 2);

    assert!(handle.unsubscribe(sub_id).expect("unsubscribe"));
    assert!(!handle.unsubscribe(sub_id).expect("double unsubscribe"));
}

#[test]
fn supervisor_handle_isolates_listener_errors_and_panics_and_rearms() {
    let handle = SupervisorHandle::new();
    let listener = Arc::new(RecordingListener::default());
    handle
        .subscribe(Arc::clone(&listener) as Arc<dyn SupervisorChangeListener>)
        .expect("subscribe");

    // Listener error increments listener_failures and re-arms wake.
    *listener.fail_next.lock().expect("lock") = true;
    handle.upsert_host(sample_host("err-1")).expect("upsert");
    assert_eq!(handle.stats().expect("stats").listener_failures, 1);
    assert_eq!(listener.signals.lock().expect("lock").len(), 0);

    // Listener panic is caught at FFI boundary, counted, and re-armed without poisoning state!
    *listener.panic_next.lock().expect("lock") = true;
    handle.upsert_host(sample_host("panic-1")).expect("upsert");
    assert_eq!(handle.stats().expect("stats").listener_failures, 2);

    // Next mutation succeeds and wakes the listener cleanly.
    handle.upsert_host(sample_host("ok-1")).expect("upsert");
    assert_eq!(listener.signals.lock().expect("lock").len(), 1);
    assert_eq!(handle.drain_events(0).expect("drain").events.len(), 3);

    // UnexpectedUniFFICallbackError never forwards raw foreign exception strings.
    let err = FfiSupervisorListenerError::from(uniffi::UnexpectedUniFFICallbackError::new(
        "SECRET_TOKEN_LEAK_123",
    ));
    assert!(!err.to_string().contains("SECRET_TOKEN_LEAK_123"));
}

#[test]
fn supervisor_handle_end_to_end_lifecycle_route_race_fencing_and_overflow() {
    let handle = SupervisorHandle::with_config(FfiSupervisorConfig {
        max_active_sockets: 2,
        max_queued_events: 4,
        keepalive_interval_ms: 45_000,
        sticky_hysteresis_ms: 15_000,
        hysteresis_rtt_margin_ms: 30,
        better_route_cooldown_ms: 300_000,
        circuit_failure_threshold: 5,
        circuit_cooldown_ms: 60_000,
        rng_seed: 7,
    })
    .expect("custom handle");

    handle
        .apply_catalog_snapshot(vec![sample_host("home")])
        .expect("snapshot");
    let _ = handle.drain_events(0).expect("clear");

    // OPT-4 background blocks redials across FFI.
    handle
        .set_lifecycle_phase(FfiSupervisorLifecyclePhase::Background, 1_000)
        .expect("bg");
    let _ = handle.take_commands().expect("cmds");
    let dialed_bg = handle
        .request_connect("home".into(), vec![], 1_100)
        .expect("connect bg");
    assert!(dialed_bg.is_empty());
    assert!(handle.subscriptions_frozen().expect("frozen"));
    assert_eq!(
        handle.connection_status("home".into()).expect("status"),
        FfiSupervisorConnectionStatus::Suspended
    );

    // Return to Active -> race direct vs relay -> direct wins -> relay event fenced out.
    handle
        .set_lifecycle_phase(FfiSupervisorLifecyclePhase::Active, 2_000)
        .expect("active");
    let _ = handle.take_commands().expect("resume cmds");
    let race_ids = handle
        .request_connect(
            "home".into(),
            vec![
                FfiSupervisorRouteCandidate {
                    route_id: "lan".into(),
                    route_kind: FfiSupervisorRouteKind::DirectLan,
                    endpoint: "192.168.1.9:8443".into(),
                    rtt_estimate_ms: Some(8),
                },
                FfiSupervisorRouteCandidate {
                    route_id: "relay".into(),
                    route_kind: FfiSupervisorRouteKind::PenRelay,
                    endpoint: "wss://relay.goat.si".into(),
                    rtt_estimate_ms: Some(60),
                },
            ],
            2_100,
        )
        .expect("race");
    assert_eq!(race_ids.len(), 2);
    let _ = handle.take_commands().expect("dial cmds");

    assert_eq!(
        handle
            .on_socket_connected("home".into(), race_ids[0].clone(), Some(8), 2_150)
            .expect("win"),
        FfiSupervisorSocketEventDisposition::Applied
    );
    let close_loser = handle.take_commands().expect("close loser");
    assert!(close_loser.iter().any(|c| matches!(
        c,
        FfiSupervisorCommand::CloseSocket { socket_id, .. } if socket_id == &race_ids[1]
    )));

    // Stale loser socket is dropped deterministically across FFI.
    assert_eq!(
        handle
            .on_socket_closed(
                "home".into(),
                race_ids[1].clone(),
                None,
                "late".into(),
                2_200
            )
            .expect("stale"),
        FfiSupervisorSocketEventDisposition::StaleDropped
    );

    // Direct address persistence round-trip across FFI.
    handle
        .update_direct_addresses(
            "home".into(),
            vec![FfiSupervisorDirectAddressHint {
                address: "192.168.1.9".into(),
                port: 8443,
                route_kind: FfiSupervisorRouteKind::DirectLan,
                observed_at_ms: 2_200,
            }],
            Some(FfiSupervisorRoutePreference::PreferDirect),
        )
        .expect("update hints");
    let json = handle.export_direct_hints_json().expect("export");
    assert!(json.contains("192.168.1.9"));

    // Bounded ring overflow (max_queued_events = 4) collapses into FullResyncRequired.
    for idx in 0..8 {
        handle
            .upsert_host(sample_host(&format!("burst-{idx}")))
            .expect("burst");
    }
    let overflow_batch = handle.drain_events(0).expect("overflow drain");
    assert!(overflow_batch.full_resync_required);
    assert!(matches!(
        overflow_batch.events.as_slice(),
        [FfiSupervisorEvent::FullResyncRequired { .. }]
    ));
}

#[test]
fn p1_6_unsubscribe_transfers_pending_wake_and_reentrant_error_does_not_duplicate() {
    // 1. Listener A gets wake, unsubscribes BEFORE draining -> Listener B immediately receives wake.
    let handle = SupervisorHandle::new();
    let listener_a = Arc::new(RecordingListener::default());
    let sub_a = handle
        .subscribe(Arc::clone(&listener_a) as Arc<dyn SupervisorChangeListener>)
        .expect("sub A");
    handle.upsert_host(sample_host("h1")).expect("h1");
    handle.upsert_host(sample_host("h2")).expect("h2");
    assert_eq!(listener_a.signals.lock().expect("lock").len(), 1);

    assert!(handle.unsubscribe(sub_a).expect("unsub A"));
    let listener_b = Arc::new(RecordingListener::default());
    let _sub_b = handle
        .subscribe(Arc::clone(&listener_b) as Arc<dyn SupervisorChangeListener>)
        .expect("sub B");
    assert_eq!(listener_b.signals.lock().expect("lock").len(), 1);
    assert_eq!(handle.drain_events(0).expect("drain").events.len(), 2);

    // 2. Reentrant callback drains rev 1, queues rev 2 (waking cycle 2), then returns Err for cycle 1.
    // Queuing rev 3 must NOT produce a third wake while cycle 2 is still undrained!
    struct ReentrantListener {
        handle: Arc<SupervisorHandle>,
        revisions: Mutex<Vec<u64>>,
    }
    impl SupervisorChangeListener for ReentrantListener {
        fn on_changes_available(
            &self,
            signal: FfiSupervisorChangeSignal,
        ) -> Result<(), FfiSupervisorListenerError> {
            let mut revs = self.revisions.lock().expect("lock");
            let first = revs.is_empty();
            revs.push(signal.revision);
            drop(revs);
            if first {
                let _ = self.handle.drain_events(0);
                let _ = self.handle.upsert_host(sample_host("rev-2"));
                return Err(FfiSupervisorListenerError::Failed {
                    reason: "outer failed after reentrant drain".into(),
                });
            }
            Ok(())
        }
    }

    let h2 = SupervisorHandle::new();
    let reentrant = Arc::new(ReentrantListener {
        handle: Arc::clone(&h2),
        revisions: Mutex::new(Vec::new()),
    });
    h2.subscribe(Arc::clone(&reentrant) as Arc<dyn SupervisorChangeListener>)
        .expect("sub reentrant");
    h2.upsert_host(sample_host("rev-1")).expect("rev-1");
    h2.upsert_host(sample_host("rev-3")).expect("rev-3");
    assert_eq!(*reentrant.revisions.lock().expect("lock"), vec![1, 2]);
}

#[test]
fn r2_p1_6_concurrent_unsubscribe_with_blocking_drop_never_loses_replacement_wake() {
    use std::sync::mpsc;

    struct BlockingDropListener {
        entered_drop: Mutex<Option<mpsc::Sender<()>>>,
        release_drop: Mutex<Option<mpsc::Receiver<()>>>,
    }
    impl SupervisorChangeListener for BlockingDropListener {
        fn on_changes_available(
            &self,
            _signal: FfiSupervisorChangeSignal,
        ) -> Result<(), FfiSupervisorListenerError> {
            Ok(())
        }
    }
    impl Drop for BlockingDropListener {
        fn drop(&mut self) {
            if let Some(tx) = self.entered_drop.lock().expect("lock").take() {
                let _ = tx.send(());
            }
            if let Some(rx) = self.release_drop.lock().expect("lock").take() {
                let _ = rx.recv();
            }
        }
    }

    let handle = SupervisorHandle::new();
    let (drop_tx, drop_rx) = mpsc::channel();
    let (rel_tx, rel_rx) = mpsc::channel();
    let listener_a = Arc::new(BlockingDropListener {
        entered_drop: Mutex::new(Some(drop_tx)),
        release_drop: Mutex::new(Some(rel_rx)),
    });
    let sub_a = handle
        .subscribe(listener_a as Arc<dyn SupervisorChangeListener>)
        .expect("sub A");
    handle.upsert_host(sample_host("pending-1")).expect("h1");

    // Thread 1 unsubscribes A and pauses inside A's destructor (outside the state lock).
    let h_unsub = Arc::clone(&handle);
    let t1 = std::thread::spawn(move || h_unsub.unsubscribe(sub_a).expect("unsub A"));

    // Wait until A's destructor has started (meaning unsubscribe already released the lock).
    drop_rx.recv().expect("entered drop");

    // While A is mid-drop, Thread 2 subscribes B: B MUST immediately receive the pending wake!
    let listener_b = Arc::new(RecordingListener::default());
    let _sub_b = handle
        .subscribe(Arc::clone(&listener_b) as Arc<dyn SupervisorChangeListener>)
        .expect("sub B");
    assert_eq!(listener_b.signals.lock().expect("lock").len(), 1);

    // Let A finish dropping and join Thread 1.
    rel_tx.send(()).expect("release drop");
    assert!(t1.join().expect("join"));
}
