//! The providers feed skips lists whose only change is when providers were last checked.

use super::*;

fn entry(checked_at: &str, version: &str) -> goat2_contracts::ServerProviderEntry {
    let mut value: serde_json::Value = serde_json::from_str(include_str!(
        "../../../goat2-contracts/tests/fixtures/server_provider_entry/codex.json"
    ))
    .expect("fixture");
    value["probe"]["checkedAt"] = serde_json::json!(checked_at);
    value["probe"]["version"] = serde_json::json!(version);
    serde_json::from_value(value).expect("provider entry")
}

/// Lets the feed task run what the last change woke (current-thread runtime).
async fn settle() {
    for _ in 0..20 {
        tokio::task::yield_now().await;
    }
}

fn frames(rx: &mut mpsc::UnboundedReceiver<Outgoing>) -> Vec<serde_json::Value> {
    let mut out = Vec::new();
    while let Ok(frame) = rx.try_recv() {
        out.push(serde_json::from_str(&frame.into_text()).expect("json"));
    }
    out
}

#[test]
fn providers_stamp_free_digest_ignores_checked_at_and_detects_real_changes() {
    let sent = vec![entry("2026-12-18T00:00:00Z", "1.0.0")];
    let stamped = vec![entry("2026-12-18T00:05:00Z", "1.0.0")];
    assert_eq!(
        providers_stamp_free_digest(&sent),
        providers_stamp_free_digest(&stamped)
    );
    assert_eq!(stamped[0].probe.checked_at, "2026-12-18T00:05:00Z");
    let same = sent.clone();
    assert_eq!(
        providers_stamp_free_digest(&sent),
        providers_stamp_free_digest(&same)
    );
    let changed = vec![entry("2026-12-18T00:05:00Z", "1.1.0")];
    assert_ne!(
        providers_stamp_free_digest(&sent),
        providers_stamp_free_digest(&changed)
    );
    let longer = vec![
        entry("2026-12-18T00:00:00Z", "1.0.0"),
        entry("2026-12-18T00:00:00Z", "1.0.0"),
    ];
    assert_ne!(
        providers_stamp_free_digest(&sent),
        providers_stamp_free_digest(&longer)
    );
}

#[test]
fn cards_seen_advance_floor_drops_covered_entries_without_forgetting_them() {
    let mut seen = CardsSeen::from_cursor(0);
    let t1 = ThreadId::from("t1");
    let t2 = ThreadId::from("t2");
    let t3 = ThreadId::from("t3");
    assert!(seen.fresh(&t1, 10));
    assert!(seen.fresh(&t2, 20));
    assert!(seen.fresh(&t3, 30));
    assert_eq!(seen.by_thread.len(), 3);

    seen.advance_floor(20);
    assert_eq!(seen.floor, 20);
    assert_eq!(seen.by_thread.len(), 1, "entries <= floor must be freed");
    assert!(seen.by_thread.contains_key(&t3));
    assert!(seen.has(&t1, 10));
    assert!(seen.has(&t2, 20));
    assert!(!seen.fresh(&t1, 20));
    assert!(seen.fresh(&t1, 21));
    assert!(seen.has(&t3, 30));
    assert!(!seen.fresh(&t3, 30));
    assert!(seen.fresh(&t3, 31));
}

#[tokio::test]
async fn multiple_providers_subscribers_receive_shared_wire_frames() {
    let (list, watch_rx) =
        tokio::sync::watch::channel(Some(vec![entry("2026-12-18T00:00:00Z", "2.0.0")]));
    let (raw_a, mut rx_a) = mpsc::unbounded_channel();
    let (raw_b, mut rx_b) = mpsc::unbounded_channel();
    let (_fa, flush_rx_a) = mpsc::unbounded_channel();
    let (_fb, flush_rx_b) = mpsc::unbounded_channel();
    let feed_a = tokio::spawn(providers(
        watch_rx.clone(),
        Tx::new(raw_a, 1 << 20),
        "sub-a".into(),
        flush_rx_a,
        false,
    ));
    let feed_b = tokio::spawn(providers(
        watch_rx,
        Tx::new(raw_b, 1 << 20),
        "sub-b".into(),
        flush_rx_b,
        true,
    ));
    settle().await;
    let fa = frames(&mut rx_a);
    let fb = frames(&mut rx_b);
    assert_eq!(fa.len(), 1);
    assert_eq!(fb.len(), 1);
    assert_eq!(fa[0]["subId"], "sub-a");
    assert!(
        fa[0].get("providerHandoff").is_none(),
        "false providerHandoff is omitted on the wire"
    );
    assert_eq!(fb[0]["subId"], "sub-b");
    assert_eq!(fb[0]["providerHandoff"], true);
    assert_eq!(fa[0]["providers"], fb[0]["providers"]);
    drop(list);
    feed_a.abort();
    feed_b.abort();
}

#[tokio::test]
async fn a_re_check_that_only_moved_check_stamps_sends_no_frame_and_a_flush_still_does() {
    let (list, watch_rx) =
        tokio::sync::watch::channel(Some(vec![entry("2026-12-18T00:00:00Z", "1.0.0")]));
    let (raw, mut rx) = mpsc::unbounded_channel();
    let (flush_tx, flush_rx) = mpsc::unbounded_channel();
    let feed = tokio::spawn(providers(
        watch_rx,
        Tx::new(raw, 1 << 20),
        "p".into(),
        flush_rx,
        false,
    ));
    settle().await;
    assert_eq!(frames(&mut rx).len(), 1, "the list once it exists");

    for minute in 1..=3 {
        list.send_replace(Some(vec![entry(
            &format!("2026-12-18T00:0{minute}:00Z"),
            "1.0.0",
        )]));
        settle().await;
        // Before: one whole providers frame for every re-check.
        assert!(frames(&mut rx).is_empty(), "re-check {minute} sent a frame");
    }

    // A refresh's flush always sends, with the newest stamps.
    let (done, answered) = oneshot::channel();
    flush_tx.send(done).expect("flush");
    answered.await.expect("flushed");
    let flushed = frames(&mut rx);
    assert_eq!(flushed.len(), 1);
    assert_eq!(
        flushed[0]["providers"][0]["probe"]["checkedAt"],
        "2026-12-18T00:03:00Z"
    );

    list.send_replace(Some(vec![entry("2026-12-18T00:09:00Z", "1.1.0")]));
    settle().await;
    let changed = frames(&mut rx);
    assert_eq!(changed.len(), 1);
    assert_eq!(changed[0]["providers"][0]["probe"]["version"], "1.1.0");
    assert_eq!(
        changed[0]["providers"][0]["probe"]["checkedAt"],
        "2026-12-18T00:09:00Z"
    );
    feed.abort();
}
