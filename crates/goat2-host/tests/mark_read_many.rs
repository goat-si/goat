//! mark_read_many on one host: one attention write and one card update for the whole batch, and a
//! thread that is gone fails alone.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::limits::MARK_READ_MANY_MAX;
use goat2_contracts::{ClientFrame, LogEvent, ThreadCreated, ThreadId};
use goat2_host::api::{CardUpdate, WsHost};
use goat2_host::bot::attention::stored_marks;
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::FakeEngine;
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;

async fn open(dir: &std::path::Path) -> Host {
    let (store, _) = LaneAStore::open(dir).unwrap();
    let host = Host::open(
        HostOptions::new(dir.to_path_buf(), 1, "t".into(), "/tmp".into()),
        Arc::new(store),
        Arc::new(FakeEngine::new(Default::default())),
        StallRecorder::open(dir).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();
    host
}

/// An unread thread: its newest line is not the person's. Returns its last seq.
fn unread_thread(host: &Host, id: &ThreadId) -> u64 {
    let created: ThreadCreated = serde_json::from_value(serde_json::json!({
        "kind": "user", "title": id.as_str(), "followUpMode": "steer",
        "engine": {
            "providerInstanceId": "codex",
            "modelSelection": {"instanceId": "codex", "model": "test-model"},
            "runtimeMode": "full-access", "cwd": "/tmp"
        }
    }))
    .unwrap();
    host.create(id, created).unwrap();
    let news: LogEvent = serde_json::from_value(serde_json::json!({
        "type": "user.notified", "kind": "result", "text": "ready"
    }))
    .unwrap();
    host.append(id, vec![news]).unwrap();
    host.store().last_seq(id).unwrap()
}

fn batch(key: &str, entries: &[(ThreadId, u64)]) -> serde_json::Value {
    let entries: Vec<_> = entries
        .iter()
        .map(|(id, seq)| serde_json::json!({"threadId": id, "seq": seq}))
        .collect();
    serde_json::json!({
        "type": "mark_read_many", "reqId": key, "clientRequestId": key, "entries": entries
    })
}

fn frame(json: serde_json::Value) -> ClientFrame {
    serde_json::from_value(json).unwrap()
}

fn unread(host: &Host, id: &ThreadId) -> bool {
    host.serve_card(host.store().card(id).unwrap()).unread
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_full_batch_is_one_update_and_one_write_and_a_missing_thread_fails_alone() {
    let dir = tempfile::tempdir().unwrap();
    let host = open(dir.path()).await;
    let mut entries: Vec<(ThreadId, u64)> = (0..MARK_READ_MANY_MAX - 1)
        .map(|i| ThreadId::from(format!("thr_{i}")))
        .map(|id| (id.clone(), unread_thread(&host, &id)))
        .collect();
    assert!(entries.iter().all(|(id, _)| unread(&host, id)));
    let known: HashSet<ThreadId> = entries.iter().map(|(id, _)| id.clone()).collect();
    let gone = ThreadId::from("gone");
    entries.insert(7, (gone.clone(), 3));
    let head = host.store().card_head();
    let mut updates = host.watch_cards();
    // Reads nothing until the batch is over, as a slow connection does.
    let mut dismissals = host.notification_dismissals().expect("dismissals");

    let value = host.command(frame(batch("many", &entries))).await.unwrap();

    let failed = value.mark_read_many.expect("a per-thread result").failed;
    assert_eq!(failed.len(), 1, "{failed:?}");
    assert_eq!(failed[0].thread_id, gone);
    assert_eq!(failed[0].reason, "thread_not_found");
    assert!(known.iter().all(|id| !unread(&host, id)));

    // Every marked card in one update, and no single refresh beside it.
    let (mut batches, mut singles) = (Vec::new(), 0);
    while let Ok(update) = updates.try_recv() {
        match update {
            CardUpdate::RefreshedMany(cards) => batches.push(cards),
            CardUpdate::Refreshed(card) if known.contains(&card.id) => singles += 1,
            _ => {}
        }
    }
    assert_eq!((batches.len(), singles), (1, 0));
    let sent: HashSet<ThreadId> = batches[0].iter().map(|card| card.id.clone()).collect();
    assert_eq!(sent, known);
    assert!(batches[0].iter().all(|card| !card.unread));
    let mut dismissed = HashSet::new();
    while let Ok(dismissal) = dismissals.try_recv() {
        dismissed.insert(dismissal.thread_id);
    }
    assert_eq!(dismissed, known, "no dismissal is dropped");
    // No cardSeq moved: a subscriber that was away gets all of them when it resumes.
    let resent: HashSet<ThreadId> = host.read_refreshed_since(head).into_iter().collect();
    assert!(known.is_subset(&resent));

    // The first file written already holds the whole batch, and nothing writes it again.
    let file = dir.path().join("ui-state.json");
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    let marks = loop {
        let marks = stored_marks(dir.path());
        if !marks.is_empty() {
            break marks;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the marks were not written"
        );
        // discipline-allow: test-fixed-sleep bounded poll (30 s) for the first write
        tokio::time::sleep(Duration::from_millis(5)).await;
    };
    assert_eq!(marks.len(), known.len());
    let written = std::fs::metadata(&file).unwrap().modified().unwrap();
    // discipline-allow: test-fixed-sleep three write delays (500 ms each) in which no second write may happen
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let later = std::fs::metadata(&file).unwrap().modified().unwrap();
    assert_eq!(written, later, "one write for the batch");
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_batch_keeps_the_highest_seq_never_goes_back_and_replays_its_result() {
    let dir = tempfile::tempdir().unwrap();
    let host = open(dir.path()).await;
    let id = ThreadId::from("thr_a");
    let last = unread_thread(&host, &id);
    let twice = batch(
        "twice",
        &[(id.clone(), last), (id.clone(), 1), ("gone".into(), 1)],
    );
    let first = host.command(frame(twice.clone())).await.unwrap();
    assert!(!unread(&host, &id), "the higher of the two seqs counts");
    // The same key answers the same per-thread result.
    let again = host.command(frame(twice)).await.unwrap();
    assert_eq!(again.deduped, Some(true));
    assert_eq!(again.mark_read_many, first.mark_read_many);
    // A later batch with an older position does not make the thread unread again.
    host.command(frame(batch("older", &[(id.clone(), 1)])))
        .await
        .unwrap();
    assert!(!unread(&host, &id));
    host.shutdown().await;
}
