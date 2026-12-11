use super::*;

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
