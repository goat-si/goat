//! Deterministic transactional publication, destination-lock concurrency, rollback preservation,
//! post-rename digest mismatch, and spill-transition progress coalescing tests for OPT-15.

use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Mutex};

use super::spill_progress::{
    MediaProgressCallback, MediaProgressUpdate, ProgressDispatcher, QueuedProgress,
};
#[cfg(unix)]
use super::spill_sink::MediaSpillSink;
#[cfg(unix)]
use super::spill_source::{MediaSpillSource, default_media_spill_source_config};
#[cfg(unix)]
use super::spill_types::{
    MEDIA_SPILL_THRESHOLD_BYTES, MediaSpillError, MediaSpillState, default_media_spill_sink_config,
};

#[cfg(unix)]
fn staged_entries(root: &std::path::Path) -> Vec<std::path::PathBuf> {
    let stage = root.join(".spill-stage");
    let Ok(rd) = std::fs::read_dir(&stage) else {
        return Vec::new();
    };
    rd.flatten().map(|e| e.path()).collect()
}

#[cfg(unix)]
#[test]
fn failed_rollback_preserves_backup_and_surfaces_rollback_error() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    let base = tempfile::tempdir().unwrap();
    let root = base.path().join("cache");
    let nested = root.join("nested");
    std::fs::create_dir_all(&nested).unwrap();
    let target = nested.join("item.bin");
    std::fs::write(&target, b"v1-sole-backup").unwrap();
    let v1_ino = std::fs::metadata(&target).unwrap().ino();

    let payload_v2 = vec![0x5Au8; MEDIA_SPILL_THRESHOLD_BYTES as usize + 1024];
    let sink = MediaSpillSink::new(
        default_media_spill_sink_config(
            "tx-rb-fail".into(),
            root.display().to_string(),
            "nested/item.bin".into(),
        ),
        None,
    )
    .unwrap();
    sink.write_chunk(payload_v2).unwrap();

    // Make `nested` read-only (`0o500`) right after `renameat` and inject a verification failure:
    // rollback's `rename_at(backup -> item.bin)` fails with kernel `EACCES`.
    let nested_for_hook = nested.clone();
    let mut hook = || -> Result<(), MediaSpillError> {
        std::fs::set_permissions(&nested_for_hook, std::fs::Permissions::from_mode(0o500))
            .map_err(|e| MediaSpillError::Io {
                reason: e.to_string(),
            })?;
        Err(MediaSpillError::Io {
            reason: "simulated verify error before rollback".into(),
        })
    };
    let err = sink.finalize_with_post_rename_hook(&mut hook).unwrap_err();

    // Restore permissions immediately so tempdir cleanup and assertions succeed.
    std::fs::set_permissions(&nested, std::fs::Permissions::from_mode(0o700)).unwrap();

    assert_eq!(sink.state(), MediaSpillState::Failed);
    let msg = err.to_string();
    assert!(
        msg.contains("rollback failed"),
        "expected rollback failure to be surfaced, got: {msg}"
    );
    let backups: Vec<_> = staged_entries(&root)
        .into_iter()
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with(".spill-bak-"))
        })
        .collect();
    assert_eq!(
        backups.len(),
        1,
        "backup must be preserved when restore fails: {backups:?}"
    );
    assert_eq!(std::fs::read(&backups[0]).unwrap(), b"v1-sole-backup");
    assert_eq!(std::fs::metadata(&backups[0]).unwrap().ino(), v1_ino);
}

#[cfg(unix)]
#[test]
fn post_rename_digest_mismatch_restores_v1_atomically() {
    use std::io::{Seek, SeekFrom, Write};
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    let base = tempfile::tempdir().unwrap();
    let root = base.path().join("cache");
    std::fs::create_dir_all(root.join("nested")).unwrap();
    let target = root.join("nested/item.bin");
    std::fs::write(&target, b"v1-before-tamper").unwrap();
    let v1_ino = std::fs::metadata(&target).unwrap().ino();

    let payload_v2 = vec![0x33u8; MEDIA_SPILL_THRESHOLD_BYTES as usize + 512];
    let sink = MediaSpillSink::new(
        default_media_spill_sink_config(
            "tx-digest-rb".into(),
            root.display().to_string(),
            "nested/item.bin".into(),
        ),
        None,
    )
    .unwrap();
    sink.write_chunk(payload_v2).unwrap();

    // Mutate one byte in place (same inode, same length, re-sealed `0o400`) right after `renameat`
    // so `verify_fd_content` hits a real `DigestMismatch` and rolls back to exact v1 inode.
    let target_for_hook = target.clone();
    let mut tamper_hook = || -> Result<(), MediaSpillError> {
        std::fs::set_permissions(&target_for_hook, std::fs::Permissions::from_mode(0o600))
            .map_err(|e| MediaSpillError::Io {
                reason: e.to_string(),
            })?;
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .open(&target_for_hook)
            .map_err(|e| MediaSpillError::Io {
                reason: e.to_string(),
            })?;
        f.seek(SeekFrom::Start(0))
            .map_err(|e| MediaSpillError::Io {
                reason: e.to_string(),
            })?;
        f.write_all(&[0xFF]).map_err(|e| MediaSpillError::Io {
            reason: e.to_string(),
        })?;
        f.sync_all().map_err(|e| MediaSpillError::Io {
            reason: e.to_string(),
        })?;
        std::fs::set_permissions(&target_for_hook, std::fs::Permissions::from_mode(0o400))
            .map_err(|e| MediaSpillError::Io {
                reason: e.to_string(),
            })?;
        Ok(())
    };

    let err = sink
        .finalize_with_post_rename_hook(&mut tamper_hook)
        .unwrap_err();
    assert!(
        matches!(err, MediaSpillError::DigestMismatch { .. }),
        "expected DigestMismatch, got {err:?}"
    );
    assert_eq!(std::fs::read(&target).unwrap(), b"v1-before-tamper");
    assert_eq!(std::fs::metadata(&target).unwrap().ino(), v1_ino);
    assert!(staged_entries(&root).is_empty());
}

#[cfg(unix)]
#[test]
fn nested_cache_roots_serialize_and_uncooperative_replacement_is_not_clobbered() {
    use std::os::unix::fs::MetadataExt;
    use std::sync::mpsc;
    use std::time::Duration;

    let base = tempfile::tempdir().unwrap();
    let outer_root = base.path().join("cache");
    let inner_root = outer_root.join("nested");
    std::fs::create_dir_all(&inner_root).unwrap();
    let target = inner_root.join("item.bin");
    std::fs::write(&target, b"v1-shared").unwrap();

    // Part A: Nested cache roots (`cache` + `nested/item.bin` vs `cache/nested` + `item.bin`)
    // serialize on the shared destination directory `flock`. Writer B cannot publish while Writer A
    // is mid-verification, so Writer A rolls back to v1 BEFORE Writer B publishes v2 cleanly.
    let payload_a = vec![0xAAu8; MEDIA_SPILL_THRESHOLD_BYTES as usize + 512];
    let payload_b = vec![0xBBu8; MEDIA_SPILL_THRESHOLD_BYTES as usize + 512];

    let sink_a = MediaSpillSink::new(
        default_media_spill_sink_config(
            "tx-outer".into(),
            outer_root.display().to_string(),
            "nested/item.bin".into(),
        ),
        None,
    )
    .unwrap();
    sink_a.write_chunk(payload_a).unwrap();

    let sink_b = MediaSpillSink::new(
        default_media_spill_sink_config(
            "tx-inner".into(),
            inner_root.display().to_string(),
            "item.bin".into(),
        ),
        None,
    )
    .unwrap();
    sink_b.write_chunk(payload_b.clone()).unwrap();

    let (entered_tx, entered_rx) = mpsc::channel();
    let (b_done_tx, b_done_rx) = mpsc::channel();

    let writer_b = std::thread::spawn(move || {
        entered_rx.recv().unwrap();
        let receipt = sink_b.finalize().expect("nested writer B must succeed");
        b_done_tx.send(()).unwrap();
        receipt
    });

    let mut hook_a = || -> Result<(), MediaSpillError> {
        entered_tx.send(()).unwrap();
        // Give Writer B time to attempt acquisition; it MUST remain blocked on `target_parent`.
        assert!(
            b_done_rx.recv_timeout(Duration::from_millis(80)).is_err(),
            "nested writer B must block on destination directory lock during Writer A verify"
        );
        Err(MediaSpillError::Io {
            reason: "simulated Writer A verify failure".into(),
        })
    };
    assert!(sink_a.finalize_with_post_rename_hook(&mut hook_a).is_err());

    let receipt_b = writer_b.join().unwrap();
    assert!(receipt_b.spilled_to_disk);
    assert_eq!(std::fs::read(&target).unwrap(), payload_b);

    // Part B: Even if an uncooperative external process bypasses `flock` and replaces `item.bin`
    // with a newer inode during post-rename verification, rollback MUST NOT overwrite that inode.
    let sink_c = MediaSpillSink::new(
        default_media_spill_sink_config(
            "tx-uncoop".into(),
            outer_root.display().to_string(),
            "nested/item.bin".into(),
        ),
        None,
    )
    .unwrap();
    sink_c
        .write_chunk(vec![0xCCu8; MEDIA_SPILL_THRESHOLD_BYTES as usize + 512])
        .unwrap();

    let external_tmp = inner_root.join("external_new.bin");
    let target_clone = target.clone();
    let mut external_ino = 0u64;
    let mut replace_hook = || -> Result<(), MediaSpillError> {
        std::fs::write(&external_tmp, b"external-newer-publication").map_err(|e| {
            MediaSpillError::Io {
                reason: e.to_string(),
            }
        })?;
        external_ino = std::fs::metadata(&external_tmp)
            .map_err(|e| MediaSpillError::Io {
                reason: e.to_string(),
            })?
            .ino();
        std::fs::rename(&external_tmp, &target_clone).map_err(|e| MediaSpillError::Io {
            reason: e.to_string(),
        })?;
        Ok(())
    };
    let err_c = sink_c
        .finalize_with_post_rename_hook(&mut replace_hook)
        .unwrap_err();
    assert!(
        err_c.to_string().contains("rollback failed"),
        "expected rollback skip error, got: {err_c}"
    );
    assert_eq!(
        std::fs::read(&target).unwrap(),
        b"external-newer-publication"
    );
    assert_eq!(std::fs::metadata(&target).unwrap().ino(), external_ino);
}

#[cfg(unix)]
#[test]
fn reader_blocks_until_unverified_publication_rolls_back() {
    use std::sync::mpsc;
    use std::time::Duration;

    let base = tempfile::tempdir().unwrap();
    let root = base.path().join("cache");
    std::fs::create_dir_all(root.join("nested")).unwrap();
    let target = root.join("nested/item.bin");
    std::fs::write(&target, b"v1-committed").unwrap();

    let sink = MediaSpillSink::new(
        default_media_spill_sink_config(
            "tx-reader-lock".into(),
            root.display().to_string(),
            "nested/item.bin".into(),
        ),
        None,
    )
    .unwrap();
    sink.write_chunk(vec![0xE1u8; MEDIA_SPILL_THRESHOLD_BYTES as usize + 1024])
        .unwrap();

    let (entered_tx, entered_rx) = mpsc::channel();
    let (opened_tx, opened_rx) = mpsc::channel();
    let root_str = root.display().to_string();

    let reader = std::thread::spawn(move || {
        entered_rx.recv().unwrap();
        let src = MediaSpillSource::open(
            default_media_spill_source_config(
                "tx-reader".into(),
                root_str,
                "nested/item.bin".into(),
            ),
            None,
        )
        .expect("reader open must succeed after rollback");
        opened_tx.send(()).unwrap();
        let mut out = Vec::new();
        loop {
            let chunk = src.read_next_chunk(4096).unwrap();
            if chunk.eof {
                break;
            }
            out.extend_from_slice(&chunk.data);
        }
        out
    });

    let mut hook = || -> Result<(), MediaSpillError> {
        entered_tx.send(()).unwrap();
        assert!(
            opened_rx.recv_timeout(Duration::from_millis(80)).is_err(),
            "reader must block on destination LOCK_SH while unverified file is in flight"
        );
        Err(MediaSpillError::Io {
            reason: "reject unverified publication".into(),
        })
    };
    assert!(sink.finalize_with_post_rename_hook(&mut hook).is_err());

    let observed = reader.join().unwrap();
    assert_eq!(
        observed, b"v1-committed",
        "reader must never observe unverified bytes"
    );
}

#[test]
fn progress_coalescing_preserves_spill_transition_under_full_queue() {
    struct Collector(Mutex<Vec<MediaProgressUpdate>>);
    impl MediaProgressCallback for Collector {
        fn on_progress(&self, update: MediaProgressUpdate) {
            self.0.lock().unwrap().push(update);
        }
    }

    let collector = Arc::new(Collector(Mutex::new(Vec::new())));
    let dispatcher = ProgressDispatcher::new(Some(collector.clone()));
    let faults = AtomicU64::new(0);

    let make = |bytes: u64, spilled: bool, completed: bool, preserve: bool| QueuedProgress {
        update: MediaProgressUpdate {
            transfer_id: "tx-coalesce".into(),
            bytes_transferred: bytes,
            total_bytes: Some(100_000),
            spilled_to_disk: spilled,
            completed,
            canceled: false,
        },
        preserve,
    };

    // Fill queue past MAX_QUEUED_PROGRESS_UPDATES (16) before spill transition.
    for i in 1..=20u64 {
        dispatcher.enqueue(make(i * 1000, false, false, false));
    }
    // Enqueue the preserved spill-transition snapshot at 65_536 bytes.
    dispatcher.enqueue(make(65_536, true, false, true));
    // Flood post-spill updates; they must coalesce onto a post-spill slot WITHOUT overwriting
    // the 65_536 spill-transition snapshot!
    for i in 1..=25u64 {
        dispatcher.enqueue(make(65_536 + i * 1000, true, false, false));
    }
    // Enqueue terminal completion.
    dispatcher.enqueue(make(100_000, true, true, true));

    dispatcher.drain(&faults);
    assert_eq!(faults.load(std::sync::atomic::Ordering::Relaxed), 0);

    let events = collector.0.lock().unwrap();
    assert!(
        events.len() <= 20,
        "queue must stay bounded, got {} events",
        events.len()
    );
    assert!(
        events
            .iter()
            .any(|e| e.spilled_to_disk && !e.completed && e.bytes_transferred == 65_536),
        "exact spill-transition snapshot must never be overwritten: {events:?}"
    );
    assert!(
        events
            .iter()
            .any(|e| e.spilled_to_disk && !e.completed && e.bytes_transferred == 90_536),
        "latest coalesced post-spill update must be delivered: {events:?}"
    );
    let last = events.last().unwrap();
    assert!(last.completed && last.bytes_transferred == 100_000);
    // Strict monotonic FIFO order across all delivered updates.
    assert!(
        events
            .windows(2)
            .all(|w| w[0].bytes_transferred <= w[1].bytes_transferred)
    );
}
