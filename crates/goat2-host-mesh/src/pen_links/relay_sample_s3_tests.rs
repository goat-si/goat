use super::*;

#[tokio::test(start_paused = true)]
async fn sample_error_preserves_last_reading() {
    let dir = tempfile::tempdir().unwrap();
    let node = PenNode::locate(
        Some(dir.path().to_str().unwrap()),
        dir.path(),
        dir.path(),
        PenChannel::Dev,
    );
    let links = PenLinks::with_transport(
        Arc::new(PenServiceTransport::new(
            node.clone(),
            dir.path().join("pen"),
        )),
        "self".into(),
        RemoteLinks::new(),
        Arc::new(Bindings::in_memory()),
        Arc::new(IdentityAlerts::default()),
        None,
    );
    let expected = BTreeMap::from([("peer".to_owned(), 42)]);
    *links.relay_day_bytes.lock().unwrap() = Some(expected.clone());
    let task = tokio::spawn(relay_sample_loop(Arc::downgrade(&links), node));
    for _ in 0..30 {
        tokio::task::yield_now().await;
    }
    assert_eq!(*links.relay_day_bytes.lock().unwrap(), Some(expected));
    task.abort();
}
