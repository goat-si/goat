//! What one received batch of forgets costs on a machine with many turn receipts.

use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use chrono::Utc;
use goat2_contracts::{
    MemoryEpisodicRetention, MemoryForgetTarget, MemoryHlc, MemoryOpKind, MemorySyncOp,
    MemoryVersionVector, ThreadId,
};

use super::{
    MAX_TRACKED_TOMBSTONES, MemoryService, TOMBSTONE_ACKS_REL_PATH,
    compute_tombstone_purge_progress,
};

const RECEIPT_FILES: usize = 12;
const FORGETS: usize = 40;

fn open(dir: &Path) -> Arc<MemoryService> {
    let service = MemoryService::open(dir.to_path_buf(), "home-mac", true, true).unwrap();
    for thread in 0..RECEIPT_FILES {
        let entry = |n: usize, id: Option<String>, path: String, excerpt: &str| {
            serde_json::json!({
                "id": format!("tmr-{n}"), "kind": "recalled", "memoryId": id, "path": path,
                "source": path, "query": "a question", "excerpt": excerpt,
                "recordedAt": "2026-12-01T00:00:00.000Z",
            })
        };
        let turn = serde_json::json!([{
            "threadId": format!("t{thread}"), "turnId": "turn-1",
            "entries": [
                entry(1, Some(format!("mem-{thread}")), "projects/a.md".into(), "Known by its id."),
                entry(2, None, format!("projects/gone-{thread}.md"), "Known by its path."),
                entry(3, None, "projects/b.md".into(), "The Walrus Codename is out."),
                entry(4, Some("kept".into()), "projects/c.md".into(), "Still true."),
            ],
            "recalledIds": [format!("mem-{thread}"), format!("projects/gone-{thread}.md:1"), "kept"],
            "writtenIds": [], "truncated": false, "incomplete": false,
            "updatedAt": "2026-12-01T00:00:00.000Z",
        }]);
        let file = service
            .memory_root()
            .join(format!(".receipts/t{thread}.json"));
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, turn.to_string()).unwrap();
    }
    service
}

/// Forget number `n`: by id, by path, or by sentence.
fn target(n: usize) -> MemoryForgetTarget {
    MemoryForgetTarget {
        tombstone_id: format!("tomb-{n}"),
        memory_id: n.is_multiple_of(3).then(|| format!("mem-{}", n / 3)),
        source_id: None,
        path: (n % 3 == 1).then(|| format!("projects/gone-{}.md", n / 3)),
        sentence: (n % 3 == 2).then(|| {
            if n == 2 {
                "walrus codename".to_owned()
            } else {
                format!("unrelated sentence {n}")
            }
        }),
    }
}

fn assert_one_pass_scrubbed_everything(service: &MemoryService, in_memory: usize) {
    for thread in 0..RECEIPT_FILES {
        let file = service
            .memory_root()
            .join(format!(".receipts/t{thread}.json"));
        let turns: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(file).unwrap()).unwrap();
        let excerpts: Vec<_> = turns[0]["entries"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|e| e["excerpt"].as_str())
            .collect();
        assert_eq!(excerpts, ["Still true."], "thread {thread}");
        let ids = turns[0]["recalledIds"].to_string();
        assert!(ids.contains("kept"), "thread {thread}: {ids}");
        assert!(
            !ids.contains("mem-") && !ids.contains("gone-"),
            "thread {thread}: {ids}"
        );
    }
    let reads = service.receipts.scrub_reads.load(Ordering::SeqCst);
    assert_eq!(
        reads + in_memory,
        RECEIPT_FILES,
        "each receipt file is read once"
    );
    let saves = service.tombstone_ack_saves.load(Ordering::SeqCst);
    assert_eq!(saves, 1, "the purge progress is written once");
}

#[tokio::test]
async fn a_snapshot_with_many_forgets_reads_each_receipt_file_once() {
    let dir = tempfile::tempdir().unwrap();
    let service = open(dir.path());
    let lines: Vec<String> = (0..FORGETS)
        .map(|n| {
            let target = target(n);
            serde_json::json!({
                "tombstoneId": target.tombstone_id, "memoryId": target.memory_id,
                "path": target.path, "sentence": target.sentence, "origin": "laptop",
                "at": "2026-12-01T00:00:00.000Z", "actor": "ui",
            })
            .to_string()
        })
        .collect();
    let vector = MemoryVersionVector::default();
    service
        .apply_snapshot(Vec::new(), lines.clone(), vector.clone(), true)
        .await
        .unwrap();
    assert_one_pass_scrubbed_everything(&service, 0);
    let progress = compute_tombstone_purge_progress(service.memory_root(), "home-mac");
    assert!(!progress.is_empty());
    assert!(progress.iter().all(|p| p.pending_devices.is_empty()));

    // The same snapshot again writes nothing.
    service
        .apply_snapshot(Vec::new(), lines, vector, true)
        .await
        .unwrap();
    assert_eq!(service.tombstone_ack_saves.load(Ordering::SeqCst), 1);
}

fn forget_op(origin: &str, n: usize) -> MemorySyncOp {
    MemorySyncOp {
        op_id: format!("op-{n}"),
        origin: origin.to_owned(),
        seq: n as u64 + 1,
        hlc: MemoryHlc {
            ms: n as u64 + 1,
            c: 0,
        },
        kind: MemoryOpKind::Forget,
        path: String::new(),
        base_hlc: None,
        base_origin: None,
        content_sha256: None,
        body: None,
        forget_target: Some(target(n)),
    }
}

/// The oldest forgets of a large batch are not followed, but the device one of them came from still has to
/// confirm the others.
#[tokio::test]
async fn a_large_batch_follows_the_newest_forgets_on_every_device_it_names() {
    let dir = tempfile::tempdir().unwrap();
    let service = open(dir.path());
    let count = MAX_TRACKED_TOMBSTONES + 10;
    let mut ops = vec![forget_op("tablet", 0)];
    ops.extend((0..count).map(|n| MemorySyncOp {
        forget_target: Some(target(n + 1)),
        ..forget_op("laptop", n)
    }));
    service.apply_remote_ops(ops).await.unwrap();

    let raw = fs::read_to_string(service.memory_root().join(TOMBSTONE_ACKS_REL_PATH)).unwrap();
    let saved: serde_json::Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(
        saved["trustedPeers"],
        serde_json::json!(["laptop", "tablet"])
    );
    let mut followed: Vec<String> = saved["tombstones"]
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect();
    followed.sort();
    let mut newest: Vec<String> = (count - MAX_TRACKED_TOMBSTONES + 1..=count)
        .map(|n| format!("tomb-{n}"))
        .collect();
    newest.sort();
    assert_eq!(followed, newest);
    let progress = compute_tombstone_purge_progress(service.memory_root(), "home-mac");
    assert!(progress.iter().all(|p| p.pending_devices == ["tablet"]));
}

#[tokio::test]
async fn a_batch_of_remote_forgets_reads_each_receipt_file_once() {
    let dir = tempfile::tempdir().unwrap();
    let service = open(dir.path());
    let ops = (0..FORGETS).map(|n| forget_op("laptop", n)).collect();
    // One thread is in memory: it is scrubbed there and saved.
    let thread = ThreadId::new("t0");
    assert!(service.receipts.latest_receipt(&thread).is_some());
    service.apply_remote_ops(ops).await.unwrap();
    assert_one_pass_scrubbed_everything(&service, 1);
    let kept = service.receipts.latest_receipt(&thread).unwrap();
    let excerpts: Vec<_> = kept
        .entries
        .iter()
        .filter_map(|e| e.excerpt.as_deref())
        .collect();
    assert_eq!(excerpts, ["Still true."]);
}

#[tokio::test]
async fn retiring_many_daily_notes_writes_the_purge_progress_once() {
    let dir = tempfile::tempdir().unwrap();
    let service = open(dir.path());
    let notes = MAX_TRACKED_TOMBSTONES + 6;
    for n in 0..notes {
        let file = service
            .memory_root()
            .join(format!("episodic/2025-01-01/device-{n}.md"));
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, "# Episodic Log\n- An old decision.\n").unwrap();
    }
    let pruned = service
        .prune_expired_episodic(MemoryEpisodicRetention::Days30, Utc::now())
        .await
        .unwrap();
    assert_eq!(pruned.pruned_shards as usize, notes);
    assert_eq!(service.tombstone_ack_saves.load(Ordering::SeqCst), 1);
}
