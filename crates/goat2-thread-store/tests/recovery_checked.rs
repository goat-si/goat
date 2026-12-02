mod common;

use common::*;
use goat2_thread_store::contract::ThreadCursor;

#[test]
fn recovery_scan_after_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let id = tid("t");
    store
        .create_thread(Some(id.clone()), created("a", "/w"))
        .unwrap();
    let lower = store.recovery_boundary(&id).unwrap();
    store.append(&id, vec![renamed("b")]).unwrap();
    drop(store);

    let (store, _) = open(dir.path());
    let (upper, lines) = store.recovery_scan(&id, &lower).unwrap();
    assert_eq!(upper.seq, lower.seq + 1);
    assert_eq!(upper.epoch, lower.epoch);
    assert_eq!(lines.len(), 1);
}

#[test]
fn fresh_boundary_accepts_large_history_but_recovery_stays_bounded() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let id = tid("t");
    store
        .create_thread(Some(id.clone()), created("a", "/w"))
        .unwrap();
    let early = store.recovery_boundary(&id).unwrap();
    store
        .append(&id, (0..513).map(|_| renamed("b")).collect())
        .unwrap();
    let boundary = store.recovery_boundary(&id).unwrap();
    // Window > 512 records fails closed.
    assert!(store.recovery_scan(&id, &early).is_err());
    // Window within 512 records succeeds even on an uncompacted > 512 history.
    let (upper, lines) = store.recovery_scan(&id, &boundary).unwrap();
    assert_eq!(upper, boundary);
    assert!(lines.is_empty());
    store
        .append_recovery_checked(&id, &boundary, vec![renamed("c")])
        .unwrap();
}

#[test]
fn checked_append_survives_compaction_and_concurrent_swap() {
    use goat2_thread_store::{Store, StoreOptions, testing};
    use std::sync::{Arc, Barrier};
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(
        Store::open(
            dir.path(),
            StoreOptions {
                compact_bytes: 1,
                ..Default::default()
            },
        )
        .unwrap()
        .0,
    );
    let id = tid("t");
    store
        .create_thread(Some(id.clone()), created("a", "/w"))
        .unwrap();
    let boundary = store.recovery_boundary(&id).unwrap();
    let reached = Arc::new(Barrier::new(2));
    let release = Arc::new(Barrier::new(2));
    testing::pause_compactions(&store, Some((reached.clone(), release.clone())));
    let worker = {
        let store = store.clone();
        let id = id.clone();
        std::thread::spawn(move || store.append(&id, full_run("r", "i", "text")).unwrap())
    };
    reached.wait();
    // While compaction is in flight, recovery_scan still fails closed.
    assert!(store.recovery_scan(&id, &boundary).is_err());
    store
        .append_recovery_checked(&id, &boundary, vec![renamed("during")])
        .unwrap();
    release.wait();
    worker.join().unwrap();
    testing::pause_compactions(&store, None);
    let compacted_boundary = store.recovery_boundary(&id).unwrap();
    let (upper, tail) = store.recovery_scan(&id, &compacted_boundary).unwrap();
    assert_eq!(upper, compacted_boundary);
    assert!(tail.is_empty());
    let (full_upper, all_after_lower) = store.recovery_scan(&id, &boundary).unwrap();
    assert_eq!(full_upper, compacted_boundary);
    assert_eq!(
        all_after_lower.len(),
        (compacted_boundary.seq - boundary.seq) as usize
    );
    store
        .append_recovery_checked(&id, &boundary, vec![renamed("after")])
        .unwrap();
    assert_eq!(store.card(&id).unwrap().unwrap().title, "after");
}

#[test]
fn checked_decision_uses_current_card_and_serializes_writers() {
    use std::sync::{Arc, mpsc};

    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let store = Arc::new(store);
    let id = tid("t");
    store
        .create_thread(Some(id.clone()), created("a", "/w"))
        .unwrap();
    let boundary = store.recovery_boundary(&id).unwrap();
    store.append(&id, vec![renamed("intervening")]).unwrap();
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let deciding_store = store.clone();
    let deciding_id = id.clone();
    let decision = std::thread::spawn(move || {
        deciding_store
            .append_recovery_decided(&deciding_id, &boundary, |card| {
                assert_eq!(card.title, "intervening");
                entered_tx.send(()).unwrap();
                release_rx.recv().unwrap();
                vec![renamed("decided")]
            })
            .unwrap()
            .unwrap()
    });
    entered_rx.recv().unwrap();
    let writing_store = store.clone();
    let writing_id = id.clone();
    let writer = std::thread::spawn(move || {
        writing_store
            .append(&writing_id, vec![renamed("after")])
            .unwrap()
    });
    release_tx.send(()).unwrap();
    let decided = decision.join().unwrap();
    let after = writer.join().unwrap();
    assert_eq!(after.lines[0].seq, decided.lines[0].seq + 1);
    assert_eq!(store.card(&id).unwrap().unwrap().title, "after");
}

#[test]
fn checked_decision_refuses_recreation_before_calling_builder() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let id = tid("t");
    store
        .create_thread(Some(id.clone()), created("a", "/w"))
        .unwrap();
    let boundary = store.recovery_boundary(&id).unwrap();
    store.delete_thread(&id).unwrap();
    store
        .create_thread(Some(id.clone()), created("new", "/w"))
        .unwrap();
    let result = store.append_recovery_decided(&id, &boundary, |_| panic!("stale decision ran"));
    assert!(result.is_err());
    assert_eq!(store.card(&id).unwrap().unwrap().title, "new");
}

#[test]
fn recovery_checked_bounds_and_recreated_thread() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let id = tid("t");
    store
        .create_thread(Some(id.clone()), created("a", "/w"))
        .unwrap();
    let lower = store.recovery_boundary(&id).unwrap();
    assert!(store.recovery_scan(&id, &lower).unwrap().1.is_empty());
    store.append(&id, vec![renamed("b")]).unwrap();
    let appended = store
        .append_recovery_checked(&id, &lower, vec![renamed("c")])
        .unwrap();
    assert_eq!(appended.lines[0].seq, lower.seq + 2);
    let (upper, lines) = store.recovery_scan(&id, &lower).unwrap();
    assert_eq!(upper.seq, lower.seq + 2);
    assert_eq!(lines.len(), 2);
    let future = ThreadCursor {
        epoch: lower.epoch.clone(),
        seq: upper.seq + 1,
    };
    assert!(store.recovery_scan(&id, &future).is_err());
    store.delete_thread(&id).unwrap();
    store
        .create_thread(Some(id.clone()), created("new", "/w"))
        .unwrap();
    assert!(
        store
            .append_recovery_checked(&id, &lower, vec![renamed("bad")])
            .is_err()
    );
}

#[test]
fn recovery_checked_refuses_replaced_log() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let id = tid("t");
    store
        .create_thread(Some(id.clone()), created("a", "/w"))
        .unwrap();
    let boundary = store.recovery_boundary(&id).unwrap();
    let path = dir.path().join("threads/t/goat.jsonl");
    let bytes = std::fs::read(&path).unwrap();
    let replacement = dir.path().join("replacement");
    std::fs::write(&replacement, bytes).unwrap();
    std::fs::rename(replacement, path).unwrap();
    assert!(
        store
            .append_recovery_checked(&id, &boundary, vec![renamed("bad")])
            .is_err()
    );
}

#[test]
fn recovery_checked_owner_retained_by_pending_writer() {
    use goat2_thread_store::{Store, StoreError, StoreOptions};
    use std::sync::{Arc, mpsc};

    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let store = Arc::new(store);
    let id = tid("t");
    store
        .create_thread(Some(id.clone()), created("a", "/w"))
        .unwrap();
    let boundary = store.recovery_boundary(&id).unwrap();
    let (release, wait) = mpsc::channel();
    let worker_store = store.clone();
    let worker = std::thread::spawn(move || {
        wait.recv().unwrap();
        worker_store
            .append_recovery_checked(&id, &boundary, vec![renamed("b")])
            .unwrap();
    });
    drop(store);
    assert!(matches!(
        Store::open(dir.path(), StoreOptions::default()),
        Err(StoreError::Locked)
    ));
    release.send(()).unwrap();
    worker.join().unwrap();
    assert!(Store::open(dir.path(), StoreOptions::default()).is_ok());
}

#[test]
fn recovery_checked_refuses_gap_and_invalid_utf8() {
    for invalid_utf8 in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = open(dir.path());
        let id = tid("t");
        store
            .create_thread(Some(id.clone()), created("a", "/w"))
            .unwrap();
        let boundary = store.recovery_boundary(&id).unwrap();
        let path = dir.path().join("threads/t/goat.jsonl");
        let mut bytes = std::fs::read(&path).unwrap();
        if invalid_utf8 {
            let pos = bytes.iter().position(|&b| b == b'a').unwrap();
            bytes[pos] = 0xff;
        } else {
            let pos = bytes.windows(7).position(|w| w == b"\"seq\":1").unwrap();
            bytes[pos + 6] = b'9';
        }
        std::fs::write(path, bytes).unwrap();
        assert!(store.recovery_scan(&id, &boundary).is_err());
        assert!(
            store
                .append_recovery_checked(&id, &boundary, vec![renamed("bad")])
                .is_err()
        );
    }
}

#[test]
fn recovery_scan_reads_compacted_zst_segments_and_active_log_in_order() {
    use goat2_thread_store::{Store, StoreOptions};

    let dir = tempfile::tempdir().unwrap();
    let opts = StoreOptions {
        compact_bytes: 1,
        ..Default::default()
    };
    let (store, _) = Store::open(dir.path(), opts.clone()).unwrap();
    let id = tid("t");
    store
        .create_thread(Some(id.clone()), created("init", "/w"))
        .unwrap();
    let lower = store.recovery_boundary(&id).unwrap();
    store.append(&id, full_run("r1", "i1", "seg-one")).unwrap();
    let mid = store.recovery_boundary(&id).unwrap();
    store.append(&id, full_run("r2", "i2", "seg-two")).unwrap();
    store.append(&id, vec![renamed("active-tail")]).unwrap();
    let expected_seq = store.card(&id).unwrap().unwrap().applied_seq;
    drop(store);

    let zst_files: Vec<_> = std::fs::read_dir(dir.path().join("threads/t"))
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| {
            e.file_name()
                .to_str()
                .is_some_and(|n| n.ends_with(".jsonl.zst"))
        })
        .collect();
    assert!(
        zst_files.len() >= 2,
        "expected at least 2 rotated .jsonl.zst segments, found {}",
        zst_files.len()
    );

    let (store, _) = Store::open(dir.path(), opts).unwrap();
    let (upper, lines) = store.recovery_scan(&id, &lower).unwrap();
    assert_eq!(upper.epoch, lower.epoch);
    assert_eq!(upper.seq, expected_seq);
    assert_eq!(lines.len(), (expected_seq - lower.seq) as usize);

    let mut texts = Vec::new();
    for (idx, raw) in lines.iter().enumerate() {
        let value: serde_json::Value = serde_json::from_slice(raw).unwrap();
        assert_eq!(
            value["seq"].as_u64(),
            Some(lower.seq + idx as u64 + 1),
            "non-contiguous seq at index {idx}"
        );
        texts.push(String::from_utf8(raw.clone()).unwrap());
    }
    let joined = texts.join("\n");
    assert!(
        joined.contains("seg-one"),
        "missing event from first .jsonl.zst"
    );
    assert!(
        joined.contains("seg-two"),
        "missing event from second .jsonl.zst"
    );
    assert!(
        joined.contains("active-tail"),
        "missing event from active goat.jsonl"
    );

    // Partial scan starting mid-history (across second segment + active log) and at head.
    let (mid_upper, mid_lines) = store.recovery_scan(&id, &mid).unwrap();
    assert_eq!(mid_upper, upper);
    assert_eq!(mid_lines.len(), (expected_seq - mid.seq) as usize);
    let (head_upper, head_lines) = store.recovery_scan(&id, &upper).unwrap();
    assert_eq!(head_upper, upper);
    assert!(head_lines.is_empty());
}

#[test]
fn recovery_scan_rejects_corrupt_or_missing_zst_segment() {
    use goat2_thread_store::{Store, StoreError, StoreOptions};

    for delete_segment in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let opts = StoreOptions {
            compact_bytes: 1,
            ..Default::default()
        };
        let (store, _) = Store::open(dir.path(), opts).unwrap();
        let id = tid("t");
        store
            .create_thread(Some(id.clone()), created("init", "/w"))
            .unwrap();
        let lower = store.recovery_boundary(&id).unwrap();
        store.append(&id, full_run("r1", "i1", "payload")).unwrap();

        let seg_path = std::fs::read_dir(dir.path().join("threads/t"))
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .find(|p| p.to_str().is_some_and(|s| s.ends_with(".jsonl.zst")))
            .expect("expected a compacted .jsonl.zst segment");

        if delete_segment {
            std::fs::remove_file(&seg_path).unwrap();
        } else {
            let mut bytes = std::fs::read(&seg_path).unwrap();
            let last = bytes.len() - 1;
            bytes[last] ^= 0xff;
            std::fs::write(&seg_path, bytes).unwrap();
        }

        let err = store.recovery_scan(&id, &lower).unwrap_err();
        assert!(
            matches!(err, StoreError::CorruptLog { .. }),
            "expected CorruptLog for corrupt/missing segment (delete={delete_segment}), got {err:?}"
        );
    }
}

#[test]
fn recovery_scan_handles_large_compacted_history_within_window_bounds() {
    use goat2_thread_store::{Store, StoreError, StoreOptions};

    let dir = tempfile::tempdir().unwrap();
    let opts = StoreOptions {
        compact_bytes: 1,
        ..Default::default()
    };
    let (store, _) = Store::open(dir.path(), opts).unwrap();
    let id = tid("t");
    store
        .create_thread(Some(id.clone()), created("init", "/w"))
        .unwrap();
    let very_old = store.recovery_boundary(&id).unwrap();

    // Write > 600 records across multiple compacted `.jsonl.zst` segments plus an active tail.
    store
        .append(&id, (0..320).map(|_| renamed("batch-1")).collect())
        .unwrap();
    store.append(&id, full_run("r1", "i1", "seg-one")).unwrap();
    store
        .append(&id, (0..280).map(|_| renamed("batch-2")).collect())
        .unwrap();
    let recent_lower = store.recovery_boundary(&id).unwrap();
    store.append(&id, full_run("r2", "i2", "seg-two")).unwrap();
    store.append(&id, vec![renamed("active-tail")]).unwrap();

    let total_seq = store.card(&id).unwrap().unwrap().applied_seq;
    assert!(
        total_seq > 600,
        "expected > 600 total records across compacted log, got {total_seq}"
    );

    // Recent window spanning the last `.jsonl.zst` segment and active `goat.jsonl` succeeds.
    let (upper, lines) = store.recovery_scan(&id, &recent_lower).unwrap();
    assert_eq!(upper.seq, total_seq);
    assert_eq!(lines.len(), (total_seq - recent_lower.seq) as usize);
    for (idx, raw) in lines.iter().enumerate() {
        let value: serde_json::Value = serde_json::from_slice(raw).unwrap();
        assert_eq!(
            value["seq"].as_u64(),
            Some(recent_lower.seq + idx as u64 + 1)
        );
    }
    let joined = lines
        .iter()
        .map(|b| String::from_utf8(b.clone()).unwrap())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(joined.contains("seg-two"));
    assert!(joined.contains("active-tail"));

    // Window > 512 records still fails closed.
    let err = store.recovery_scan(&id, &very_old).unwrap_err();
    assert!(
        matches!(err, StoreError::CorruptLog { .. }),
        "expected CorruptLog when window exceeds 512 records, got {err:?}"
    );
}

#[test]
fn recovery_scan_rejects_oversized_no_newline_zst_segment() {
    use goat2_thread_store::{Store, StoreError, StoreOptions};
    use std::io::Write;

    let dir = tempfile::tempdir().unwrap();
    let opts = StoreOptions {
        compact_bytes: 1,
        ..Default::default()
    };
    let (store, _) = Store::open(dir.path(), opts).unwrap();
    let id = tid("t");
    store
        .create_thread(Some(id.clone()), created("init", "/w"))
        .unwrap();
    let lower = store.recovery_boundary(&id).unwrap();
    store.append(&id, full_run("r1", "i1", "payload")).unwrap();

    let seg_path = std::fs::read_dir(dir.path().join("threads/t"))
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .find(|p| p.to_str().is_some_and(|s| s.ends_with(".jsonl.zst")))
        .expect("expected compacted .jsonl.zst segment");

    // Replace the segment with a valid zstd stream containing > 16 MiB with no newline.
    {
        let file = std::fs::File::create(&seg_path).unwrap();
        let mut enc = zstd::stream::write::Encoder::new(file, 3).unwrap();
        enc.include_checksum(true).unwrap();
        let chunk = vec![b'a'; 64 * 1024];
        for _ in 0..257 {
            enc.write_all(&chunk).unwrap();
        }
        enc.finish().unwrap();
    }

    let err = store.recovery_scan(&id, &lower).unwrap_err();
    assert!(
        matches!(err, StoreError::CorruptLog { .. }),
        "expected CorruptLog for oversized no-newline zstd payload, got {err:?}"
    );
}

#[test]
fn recovery_scan_handles_large_uncompacted_history_within_window_bounds() {
    use goat2_thread_store::StoreError;

    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let id = tid("t");
    store
        .create_thread(Some(id.clone()), created("init", "/w"))
        .unwrap();
    let very_old = store.recovery_boundary(&id).unwrap();

    // Write > 512 records without compaction (no .jsonl.zst segments).
    store
        .append(&id, (0..589).map(|_| renamed("older")).collect())
        .unwrap();
    let recent_lower = store.recovery_boundary(&id).unwrap();
    store
        .append(
            &id,
            (0..11).map(|i| renamed(&format!("recent-{i}"))).collect(),
        )
        .unwrap();

    let zst_count = std::fs::read_dir(dir.path().join("threads/t"))
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| {
            e.file_name()
                .to_str()
                .is_some_and(|n| n.ends_with(".jsonl.zst"))
        })
        .count();
    assert_eq!(
        zst_count, 0,
        "expected uncompacted log with 0 .jsonl.zst segments"
    );

    let total_seq = store.card(&id).unwrap().unwrap().applied_seq;
    assert_eq!(total_seq, 601);

    // Recent window (11 records <= 512) succeeds on uncompacted > 512 log.
    let (upper, lines) = store.recovery_scan(&id, &recent_lower).unwrap();
    assert_eq!(upper.seq, total_seq);
    assert_eq!(lines.len(), 11);
    for (idx, raw) in lines.iter().enumerate() {
        let value: serde_json::Value = serde_json::from_slice(raw).unwrap();
        assert_eq!(
            value["seq"].as_u64(),
            Some(recent_lower.seq + idx as u64 + 1)
        );
    }

    // Empty window at head also succeeds.
    let (head_upper, head_lines) = store.recovery_scan(&id, &upper).unwrap();
    assert_eq!(head_upper, upper);
    assert!(head_lines.is_empty());

    // Window > 512 records still fails closed.
    let err = store.recovery_scan(&id, &very_old).unwrap_err();
    assert!(
        matches!(err, StoreError::CorruptLog { .. }),
        "expected CorruptLog when uncompacted window exceeds 512 records, got {err:?}"
    );
}

#[test]
fn recovery_scan_rejects_oversized_decompressed_zst_segment_and_extra_lines() {
    use goat2_thread_store::{Store, StoreError, StoreOptions};
    use std::io::Write;

    let dir = tempfile::tempdir().unwrap();
    let opts = StoreOptions {
        compact_bytes: 1,
        ..Default::default()
    };
    let (store, _) = Store::open(dir.path(), opts).unwrap();
    let id = tid("t");
    store
        .create_thread(Some(id.clone()), created("init", "/w"))
        .unwrap();

    // Append 265 rename events before a full_run so they compact into a single .jsonl.zst
    // segment, with `recent_lower` near the end of that segment.
    store
        .append(&id, (0..265).map(|_| renamed("pad")).collect())
        .unwrap();
    let recent_lower = store.recovery_boundary(&id).unwrap();
    store
        .append(&id, full_run("r1", "i1", "tail-payload"))
        .unwrap();

    let seg_path = std::fs::read_dir(dir.path().join("threads/t"))
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .find(|p| p.to_str().is_some_and(|s| s.ends_with(".jsonl.zst")))
        .expect("expected compacted .jsonl.zst segment");

    // Read the legitimate segment lines so we preserve valid seqs/schema for lines > recent_lower.
    let orig_lines: Vec<String> = {
        let f = std::fs::File::open(&seg_path).unwrap();
        let dec = zstd::stream::read::Decoder::new(f).unwrap();
        std::io::BufRead::lines(std::io::BufReader::new(dec))
            .map(|l| l.unwrap())
            .collect()
    };
    assert!(orig_lines.len() >= 266);

    // 1) Craft a zstd bomb whose individual lines are each ~512 KiB (< 16 MiB per-line limit)
    //    and fall at or before `recent_lower` (so retained_bytes stays tiny), while total
    //    decompressed segment size exceeds 128 MiB.
    {
        let file = std::fs::File::create(&seg_path).unwrap();
        let mut enc = zstd::stream::write::Encoder::new(file, 3).unwrap();
        enc.include_checksum(true).unwrap();
        let big_title = "a".repeat(512 * 1024);
        for (idx, orig) in orig_lines.iter().enumerate() {
            let seq = (idx + 1) as u64;
            if seq >= 2 && seq <= recent_lower.seq {
                let mut val: serde_json::Value = serde_json::from_str(orig).unwrap();
                val["title"] = serde_json::Value::String(big_title.clone());
                serde_json::to_writer(&mut enc, &val).unwrap();
                enc.write_all(b"\n").unwrap();
            } else {
                enc.write_all(orig.as_bytes()).unwrap();
                enc.write_all(b"\n").unwrap();
            }
        }
        enc.finish().unwrap();
    }

    let err = store.recovery_scan(&id, &recent_lower).unwrap_err();
    assert!(
        matches!(err, StoreError::CorruptLog { .. }),
        "expected CorruptLog for >128 MiB decompressed zstd segment, got {err:?}"
    );

    // 2) Craft a segment with an extra trailing line beyond `seg.last`.
    {
        let file = std::fs::File::create(&seg_path).unwrap();
        let mut enc = zstd::stream::write::Encoder::new(file, 3).unwrap();
        enc.include_checksum(true).unwrap();
        for orig in &orig_lines {
            enc.write_all(orig.as_bytes()).unwrap();
            enc.write_all(b"\n").unwrap();
        }
        enc.write_all(orig_lines.last().unwrap().as_bytes())
            .unwrap();
        enc.write_all(b"\n").unwrap();
        enc.finish().unwrap();
    }

    let err = store.recovery_scan(&id, &recent_lower).unwrap_err();
    assert!(
        matches!(err, StoreError::CorruptLog { .. }),
        "expected CorruptLog for extra trailing line in .jsonl.zst segment, got {err:?}"
    );
}

#[test]
fn read_page_and_read_raw_handle_compacted_segment_and_reject_extra_or_oversized_lines() {
    use goat2_thread_store::{Store, StoreError, StoreOptions};
    use std::io::Write;

    enum Tamper {
        ExtraLine,
        OversizedLine,
    }

    for tamper in [Tamper::ExtraLine, Tamper::OversizedLine] {
        for use_read_page in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let opts = StoreOptions {
                compact_bytes: 1,
                ..Default::default()
            };
            let (store, _) = Store::open(dir.path(), opts).unwrap();
            let id = tid("t");
            store
                .create_thread(Some(id.clone()), created("init", "/w"))
                .unwrap();
            store
                .append(&id, full_run("r1", "i1", "compacted-body"))
                .unwrap();
            let head_seq = store.card(&id).unwrap().unwrap().applied_seq;

            // Normal compacted segment reads succeed cleanly via both read_page and read_raw.
            let page = store.read_page(&id, head_seq + 1, 64).unwrap();
            assert!(!page.lines.is_empty());
            let raw = store.read_raw(&id, 0, 64).unwrap();
            assert_eq!(raw.len(), head_seq as usize);

            let seg_path = std::fs::read_dir(dir.path().join("threads/t"))
                .unwrap()
                .filter_map(|e| e.ok())
                .map(|e| e.path())
                .find(|p| p.to_str().is_some_and(|s| s.ends_with(".jsonl.zst")))
                .expect("expected compacted .jsonl.zst segment");

            let orig_lines: Vec<String> = {
                let f = std::fs::File::open(&seg_path).unwrap();
                let dec = zstd::stream::read::Decoder::new(f).unwrap();
                std::io::BufRead::lines(std::io::BufReader::new(dec))
                    .map(|l| l.unwrap())
                    .collect()
            };
            assert!(!orig_lines.is_empty());

            {
                let file = std::fs::File::create(&seg_path).unwrap();
                let mut enc = zstd::stream::write::Encoder::new(file, 3).unwrap();
                enc.include_checksum(true).unwrap();
                match tamper {
                    Tamper::ExtraLine => {
                        for orig in &orig_lines {
                            enc.write_all(orig.as_bytes()).unwrap();
                            enc.write_all(b"\n").unwrap();
                        }
                        enc.write_all(orig_lines.last().unwrap().as_bytes())
                            .unwrap();
                        enc.write_all(b"\n").unwrap();
                    }
                    Tamper::OversizedLine => {
                        let chunk = vec![b'x'; 64 * 1024];
                        for _ in 0..257 {
                            enc.write_all(&chunk).unwrap();
                        }
                        enc.write_all(b"\n").unwrap();
                    }
                }
                enc.finish().unwrap();
            }

            let err = if use_read_page {
                store.read_page(&id, head_seq + 1, 64).unwrap_err()
            } else {
                store.read_raw(&id, 0, 64).unwrap_err()
            };
            assert!(
                matches!(err, StoreError::CorruptLog { .. }),
                "expected CorruptLog (use_read_page={use_read_page}), got {err:?}"
            );
        }
    }
}
