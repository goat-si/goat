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
fn only_check_stamps_moved_compares_everything_else() {
    let sent = vec![entry("2026-12-18T00:00:00Z", "1.0.0")];
    let mut stamped = vec![entry("2026-12-18T00:05:00Z", "1.0.0")];
    assert!(only_check_stamps_moved(&sent, &mut stamped));
    // The new stamp stays on the list it came with.
    assert_eq!(stamped[0].probe.checked_at, "2026-12-18T00:05:00Z");
    let mut same = sent.clone();
    assert!(only_check_stamps_moved(&sent, &mut same));
    let mut changed = vec![entry("2026-12-18T00:05:00Z", "1.1.0")];
    assert!(!only_check_stamps_moved(&sent, &mut changed));
    let mut longer = vec![
        entry("2026-12-18T00:00:00Z", "1.0.0"),
        entry("2026-12-18T00:00:00Z", "1.0.0"),
    ];
    assert!(!only_check_stamps_moved(&sent, &mut longer));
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
