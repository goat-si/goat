use super::*;

#[tokio::test(start_paused = true)]
async fn slow_status_dial_has_its_own_budget() {
    struct Slow(ScriptedStatusTransport);
    impl PeerTransport for Slow {
        fn open(&self, target: ServiceTarget) -> TransportFuture {
            let inner = self.0.open(target);
            Box::pin(async move {
                // discipline-allow: test-fixed-sleep paused time: the fake transport's cold dial takes 5 s of virtual time
                tokio::time::sleep(Duration::from_secs(5)).await;
                inner.await
            })
        }
    }
    let bindings = Arc::new(Bindings::in_memory());
    bindings.check_and_bind("device-a", A, T).unwrap();
    let pen = PenLinks::with_transport(
        Arc::new(Slow(ScriptedStatusTransport {
            device: "device-a".into(),
            calls: Mutex::new(Default::default()),
            fallback_outcome: Some(sample_peer_status("device-a", T)),
        })),
        "self".into(),
        RemoteLinks::new(),
        bindings,
        Arc::new(IdentityAlerts::default()),
        None,
    );
    pen.sync(&[member(A)]);
    pen.members.lock().unwrap().get_mut(A).unwrap().last_hello = Some(hello("device-a"));
    assert!(
        pen.fetch_host_status_for_member(A, "device-a")
            .await
            .is_ok()
    );
    assert!(!pen.members.lock().unwrap().get(A).unwrap().host_unreachable);
    pen.stop();
}

#[tokio::test]
async fn status_unreachable_requires_two_consecutive_failures() {
    let bindings = Arc::new(Bindings::in_memory());
    bindings.check_and_bind("device-a", A, T).unwrap();
    let pen = links(bindings, Arc::new(IdentityAlerts::default()));
    pen.sync(&[member(A)]);
    let generation = pen.members.lock().unwrap().get(A).unwrap().member_gen;
    let fail = || pen.on_rpc_unreachable(A, "device-a", generation, pen.next_gen());
    let unreachable = || pen.members.lock().unwrap().get(A).unwrap().host_unreachable;
    fail();
    assert!(!unreachable(), "first failure must not mark unreachable");
    assert_eq!(
        pen.record_host_status(
            A,
            "device-a",
            generation,
            pen.next_gen(),
            hello("device-a"),
            &sample_peer_status("device-a", T),
            0,
            0,
            false
        ),
        RecordStatusOutcome::Applied
    );
    fail();
    assert!(!unreachable(), "success resets the failure count");
    fail();
    assert!(
        unreachable(),
        "second consecutive failure marks unreachable"
    );
    pen.stop();
}

#[tokio::test(start_paused = true)]
async fn unlinked_status_probe_prioritizes_direct_over_relay() {
    struct RecordingTransport(Arc<Mutex<Vec<String>>>);
    impl PeerTransport for RecordingTransport {
        fn open(&self, target: ServiceTarget) -> TransportFuture {
            self.0.lock().unwrap().push(target.node_id);
            Box::pin(async { Err(LinkError::Refused) })
        }
    }
    let opened = Arc::new(Mutex::new(Vec::new()));
    let remote = RemoteLinks::new();
    let bindings = Arc::new(Bindings::in_memory());
    bindings.check_and_bind("device-a", A, T).unwrap();
    bindings.check_and_bind("device-b", B, T).unwrap();
    let pen = PenLinks::with_transport(
        Arc::new(RecordingTransport(opened.clone())),
        "self".into(),
        remote.clone(),
        bindings,
        Arc::new(IdentityAlerts::default()),
        None,
    );
    pen.sync(&[member(A), member(B)]);
    pen.record_connection_path(A, true, Some("https://relay.example".into()));
    let mut held = Vec::new();
    for _ in 0..goat2_mesh::connect::DIAL_SLOTS {
        held.push(remote.gate().admit(DialRank::Direct).await);
    }
    let relay = tokio::spawn({
        let pen = pen.clone();
        async move { pen.probe_unlinked_host_status(A, "device-a").await }
    });
    tokio::task::yield_now().await;
    let direct = tokio::spawn({
        let pen = pen.clone();
        async move { pen.probe_unlinked_host_status(B, "device-b").await }
    });
    tokio::task::yield_now().await;
    drop(held.pop());
    for _ in 0..10 {
        tokio::task::yield_now().await;
    }
    assert_eq!(opened.lock().unwrap().first().map(String::as_str), Some(B));
    drop(held);
    relay.await.unwrap();
    direct.await.unwrap();
    pen.stop();
}
