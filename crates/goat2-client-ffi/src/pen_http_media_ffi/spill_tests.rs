//! Deterministic unit tests for OPT-15 zero-copy media spill, digests, progress, and sources.

#[cfg(unix)]
use std::path::Path;
#[cfg(unix)]
use std::sync::atomic::{AtomicU64, Ordering};
#[cfg(unix)]
use std::sync::{Arc, Mutex};

#[cfg(unix)]
use sha2::{Digest, Sha256};

#[cfg(unix)]
use super::spill_path::{STAGING_DIR_NAME, encode_hex_lower};
#[cfg(unix)]
use super::spill_progress::ProgressClock;
use super::*;

#[cfg(unix)]
pub(super) struct FakeClock(AtomicU64);

#[cfg(unix)]
impl FakeClock {
    pub(super) fn new() -> Arc<Self> {
        Arc::new(Self(AtomicU64::new(0)))
    }

    pub(super) fn advance(&self, ms: u64) {
        self.0.fetch_add(ms, Ordering::Relaxed);
    }
}

#[cfg(unix)]
impl ProgressClock for FakeClock {
    fn now_ms(&self) -> u64 {
        self.0.load(Ordering::Relaxed)
    }
}

#[cfg(unix)]
pub(super) struct RecordingProgress {
    updates: Mutex<Vec<MediaProgressUpdate>>,
    panic_on_emit: bool,
}

#[cfg(unix)]
impl RecordingProgress {
    pub(super) fn new(panic_on_emit: bool) -> Arc<Self> {
        Arc::new(Self {
            updates: Mutex::new(Vec::new()),
            panic_on_emit,
        })
    }

    pub(super) fn take(&self) -> Vec<MediaProgressUpdate> {
        self.updates.lock().unwrap().clone()
    }
}

#[cfg(unix)]
impl MediaProgressCallback for RecordingProgress {
    fn on_progress(&self, update: MediaProgressUpdate) {
        self.updates.lock().unwrap().push(update);
        assert!(!self.panic_on_emit, "simulated foreign callback throw");
    }
}

#[cfg(unix)]
pub(super) fn sha256_hex(bytes: &[u8]) -> String {
    encode_hex_lower(&Sha256::digest(bytes))
}

#[cfg(unix)]
pub(super) fn has_staged_files(cache_root: &Path) -> bool {
    let Ok(entries) = std::fs::read_dir(cache_root.join(STAGING_DIR_NAME)) else {
        return false;
    };
    entries
        .flatten()
        .any(|e| e.file_name().to_string_lossy().starts_with(".spill-"))
}

#[cfg(unix)]
#[test]
fn small_payload_at_or_below_64kib_stays_inline_without_disk_spill() {
    let dir = tempfile::tempdir().unwrap();
    let payload = vec![0x42u8; MEDIA_SPILL_THRESHOLD_BYTES as usize];
    let expected_hash = sha256_hex(&payload);
    let mut cfg = default_media_spill_sink_config(
        "tx-inline".into(),
        dir.path().display().to_string(),
        "items/small.bin".into(),
    );
    cfg.expected_total_bytes = Some(payload.len() as u64);
    cfg.expected_sha256_hex = Some(expected_hash.clone());

    let sink = MediaSpillSink::new(cfg, None).unwrap();
    assert_eq!(
        sink.write_chunk(payload.clone()).unwrap(),
        payload.len() as u64
    );
    assert!(!sink.is_spilled());
    assert_eq!(sink.in_memory_bytes(), MEDIA_SPILL_THRESHOLD_BYTES);

    let receipt = sink.finalize().unwrap();
    assert!(!receipt.spilled_to_disk);
    assert!(receipt.spilled_path.is_none());
    assert_eq!(receipt.inline_bytes.as_deref(), Some(payload.as_slice()));
    assert_eq!(receipt.sha256_hex, expected_hash);
    assert_eq!(sink.state(), MediaSpillState::Finalized);
    assert!(!dir.path().join("items/small.bin").exists());
    assert!(!has_staged_files(dir.path()));
}

#[cfg(unix)]
#[test]
fn payload_over_64kib_spills_atomically_with_bounded_ram_and_verified_receipt() {
    let dir = tempfile::tempdir().unwrap();
    let payload: Vec<u8> = (0..(MEDIA_SPILL_THRESHOLD_BYTES as usize + 12_345))
        .map(|i| (i.wrapping_mul(31) % 251) as u8)
        .collect();
    let expected_hash = sha256_hex(&payload);
    let clock = FakeClock::new();
    let progress = RecordingProgress::new(false);

    let mut cfg = default_media_spill_sink_config(
        "tx-spill".into(),
        dir.path().display().to_string(),
        "media/2026/video.bin".into(),
    );
    cfg.expected_total_bytes = Some(payload.len() as u64);
    cfg.expected_sha256_hex = Some(expected_hash.clone());

    let sink = MediaSpillSink::with_clock(cfg, Some(progress.clone()), clock.clone()).unwrap();
    sink.write_chunk(payload[..32 * 1024].to_vec()).unwrap();
    assert!(!sink.is_spilled());
    assert_eq!(sink.in_memory_bytes(), 32 * 1024);

    clock.advance(20);
    sink.write_chunk(payload[32 * 1024..].to_vec()).unwrap();
    assert!(sink.is_spilled());
    assert_eq!(sink.in_memory_bytes(), 0);
    let staged = sink.staged_path_for_test().expect("staged file exists");
    assert!(staged.exists());
    assert!(!dir.path().join("media/2026/video.bin").exists());

    let receipt = sink.finalize().unwrap();
    assert!(receipt.spilled_to_disk);
    assert!(receipt.inline_bytes.is_none());
    assert_eq!(receipt.bytes_written, payload.len() as u64);
    assert_eq!(receipt.sha256_hex, expected_hash);
    assert!(!staged.exists());

    // Open the actual returned receipt path and confirm exact verified bytes.
    let committed = Path::new(receipt.spilled_path.as_deref().unwrap());
    assert!(committed.exists());
    let read_bytes = std::fs::read(committed).unwrap();
    assert_eq!(read_bytes, payload);
    assert_eq!(sha256_hex(&read_bytes), receipt.sha256_hex);
    assert!(!has_staged_files(dir.path()));

    let updates = progress.take();
    assert!(updates.iter().any(|u| u.spilled_to_disk && !u.completed));
    let last = updates.last().expect("terminal update");
    assert!(last.completed);
    assert!(!last.canceled);
    assert_eq!(last.bytes_transferred, payload.len() as u64);
}

#[cfg(unix)]
#[test]
fn expected_sha256_and_size_mismatches_reject_commit_and_cleanup_staging() {
    let dir = tempfile::tempdir().unwrap();
    let payload = vec![0xAAu8; MEDIA_SPILL_THRESHOLD_BYTES as usize + 512];

    let mut cfg = default_media_spill_sink_config(
        "tx-bad-sha".into(),
        dir.path().display().to_string(),
        "bad_sha.bin".into(),
    );
    cfg.expected_sha256_hex = Some("0".repeat(64));
    let sink = MediaSpillSink::new(cfg, None).unwrap();
    sink.write_chunk(payload.clone()).unwrap();
    let staged = sink.staged_path_for_test().unwrap();
    assert!(staged.exists());
    assert!(matches!(
        sink.finalize().unwrap_err(),
        MediaSpillError::DigestMismatch { .. }
    ));
    assert_eq!(sink.state(), MediaSpillState::Failed);
    assert!(!staged.exists());
    assert!(!dir.path().join("bad_sha.bin").exists());

    let mut cfg = default_media_spill_sink_config(
        "tx-bad-size".into(),
        dir.path().display().to_string(),
        "bad_size.bin".into(),
    );
    cfg.expected_total_bytes = Some(payload.len() as u64 + 1);
    let sink = MediaSpillSink::new(cfg, None).unwrap();
    sink.write_chunk(payload).unwrap();
    let staged = sink.staged_path_for_test().unwrap();
    assert!(matches!(
        sink.finalize().unwrap_err(),
        MediaSpillError::SizeMismatch { .. }
    ));
    assert_eq!(sink.state(), MediaSpillState::Failed);
    assert!(!staged.exists());
    assert!(!dir.path().join("bad_size.bin").exists());
}

#[cfg(unix)]
#[test]
fn explicit_cancel_and_drop_clean_up_staged_files_and_reject_further_calls() {
    let dir = tempfile::tempdir().unwrap();
    let payload = vec![0x77u8; MEDIA_SPILL_THRESHOLD_BYTES as usize + 1024];

    let progress = RecordingProgress::new(false);
    let cfg = default_media_spill_sink_config(
        "tx-cancel".into(),
        dir.path().display().to_string(),
        "cancel.bin".into(),
    );
    let sink = MediaSpillSink::new(cfg, Some(progress.clone())).unwrap();
    sink.write_chunk(payload.clone()).unwrap();
    let staged = sink.staged_path_for_test().unwrap();
    assert!(staged.exists());
    assert!(sink.cancel());
    assert!(!sink.cancel());
    assert!(!staged.exists());
    assert_eq!(sink.state(), MediaSpillState::Canceled);
    assert_eq!(
        sink.write_chunk(vec![1, 2, 3]).unwrap_err(),
        MediaSpillError::Canceled
    );
    assert_eq!(sink.finalize().unwrap_err(), MediaSpillError::Canceled);
    assert!(
        progress
            .take()
            .last()
            .is_some_and(|u| u.canceled && !u.completed)
    );

    let cfg = default_media_spill_sink_config(
        "tx-drop".into(),
        dir.path().display().to_string(),
        "dropped.bin".into(),
    );
    let staged_dropped = {
        let sink = MediaSpillSink::new(cfg, None).unwrap();
        sink.write_chunk(payload).unwrap();
        let p = sink.staged_path_for_test().unwrap();
        assert!(p.exists());
        p
    };
    assert!(!staged_dropped.exists());
    assert!(!dir.path().join("dropped.bin").exists());
}

#[cfg(unix)]
#[test]
fn progress_throttling_reentrancy_concurrency_and_panic_isolation() {
    let dir = tempfile::tempdir().unwrap();
    let clock = FakeClock::new();
    let progress = RecordingProgress::new(false);

    let mut cfg = default_media_spill_sink_config(
        "tx-throttle".into(),
        dir.path().display().to_string(),
        "streamed.bin".into(),
    );
    cfg.progress_min_interval_ms = Some(16);
    cfg.progress_min_bytes = Some(16 * 1024);

    let sink = MediaSpillSink::with_clock(cfg, Some(progress.clone()), clock.clone()).unwrap();
    for _ in 0..200 {
        clock.advance(1);
        sink.write_chunk(vec![0x11u8; 1024]).unwrap();
    }
    assert!(sink.finalize().unwrap().spilled_to_disk);
    let updates = progress.take();
    assert!(updates.len() >= 3 && updates.len() <= 20);
    assert!(updates.last().unwrap().completed);

    // Re-entrant cancel inside on_progress must not deadlock and must preserve FIFO order.
    struct ReentrantCancel {
        sink_slot: Mutex<Option<Arc<MediaSpillSink>>>,
        seen: Mutex<Vec<MediaProgressUpdate>>,
    }
    impl MediaProgressCallback for ReentrantCancel {
        fn on_progress(&self, update: MediaProgressUpdate) {
            self.seen.lock().unwrap().push(update.clone());
            if !update.canceled
                && !update.completed
                && let Some(s) = self.sink_slot.lock().unwrap().clone()
            {
                s.cancel();
            }
        }
    }
    let reentrant = Arc::new(ReentrantCancel {
        sink_slot: Mutex::new(None),
        seen: Mutex::new(Vec::new()),
    });
    let mut r_cfg = default_media_spill_sink_config(
        "tx-reentrant".into(),
        dir.path().display().to_string(),
        "reentrant.bin".into(),
    );
    r_cfg.progress_min_interval_ms = Some(0);
    r_cfg.progress_min_bytes = Some(1);
    let r_sink = MediaSpillSink::new(r_cfg, Some(reentrant.clone())).unwrap();
    *reentrant.sink_slot.lock().unwrap() = Some(Arc::clone(&r_sink));
    r_sink
        .write_chunk(vec![0x33u8; MEDIA_SPILL_THRESHOLD_BYTES as usize + 64])
        .unwrap();
    assert_eq!(r_sink.state(), MediaSpillState::Canceled);
    let seen = reentrant.seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 2);
    assert!(!seen[0].canceled && seen[0].spilled_to_disk);
    assert!(seen[1].canceled && !seen[1].completed);

    // Multi-threaded writers + cancel never deliver an intermediate update after terminal.
    let mt_progress = RecordingProgress::new(false);
    let mut mt_cfg = default_media_spill_sink_config(
        "tx-mt".into(),
        dir.path().display().to_string(),
        "mt.bin".into(),
    );
    mt_cfg.progress_min_interval_ms = Some(0);
    mt_cfg.progress_min_bytes = Some(1);
    let mt_sink = MediaSpillSink::new(mt_cfg, Some(mt_progress.clone())).unwrap();
    let s1 = Arc::clone(&mt_sink);
    let s2 = Arc::clone(&mt_sink);
    let t1 = std::thread::spawn(move || {
        for _ in 0..32 {
            if s1.write_chunk(vec![1u8; 4096]).is_err() {
                break;
            }
        }
    });
    let t2 = std::thread::spawn(move || {
        for _ in 0..8 {
            let _ = s2.write_chunk(vec![2u8; 4096]);
        }
        s2.cancel();
    });
    t1.join().unwrap();
    t2.join().unwrap();
    let mt_updates = mt_progress.take();
    assert!(mt_updates.last().is_some_and(|u| u.canceled));
    assert!(
        mt_updates[..mt_updates.len() - 1]
            .iter()
            .all(|u| !u.canceled && !u.completed)
    );

    // Foreign callback panic is caught and counted without poisoning.
    let panicking = RecordingProgress::new(true);
    let p_cfg = default_media_spill_sink_config(
        "tx-cb-panic".into(),
        dir.path().display().to_string(),
        "cb_panic.bin".into(),
    );
    let p_sink = MediaSpillSink::new(p_cfg, Some(panicking)).unwrap();
    p_sink.write_chunk(vec![0x55u8; 128]).unwrap();
    assert_eq!(p_sink.finalize().unwrap().bytes_written, 128);
    assert_eq!(p_sink.callback_faults(), 1);
}

#[cfg(unix)]
#[test]
fn spill_source_verifies_sha256_detects_mismatch_truncation_growth_and_cancels() {
    let dir = tempfile::tempdir().unwrap();
    let payload: Vec<u8> = (0..150_000).map(|i| (i % 251) as u8).collect();
    let expected_hash = sha256_hex(&payload);
    let blob_path = dir.path().join("blob.bin");
    std::fs::write(&blob_path, &payload).unwrap();

    // Happy-path chunked stream + SHA-256 verification.
    let clock = FakeClock::new();
    let progress = RecordingProgress::new(false);
    let mut cfg = default_media_spill_source_config(
        "tx-src-ok".into(),
        dir.path().display().to_string(),
        "blob.bin".into(),
    );
    cfg.expected_sha256_hex = Some(expected_hash.clone());
    let src =
        MediaSpillSource::open_with_clock(cfg, Some(progress.clone()), clock.clone()).unwrap();
    assert_eq!(src.total_bytes(), payload.len() as u64);
    let mut collected = Vec::new();
    let final_hash;
    loop {
        clock.advance(20);
        let chunk = src.read_next_chunk(32 * 1024).unwrap();
        assert!(chunk.data.len() <= 32 * 1024);
        if chunk.eof {
            final_hash = chunk.sha256_hex;
            break;
        }
        assert_eq!(chunk.offset, collected.len() as u64);
        collected.extend_from_slice(&chunk.data);
    }
    assert_eq!(collected, payload);
    assert_eq!(final_hash.as_deref(), Some(expected_hash.as_str()));
    assert_eq!(src.state(), MediaSpillState::Finalized);
    assert!(progress.take().last().unwrap().completed);

    // Source digest mismatch detected on EOF.
    let mut bad_cfg = default_media_spill_source_config(
        "tx-src-bad".into(),
        dir.path().display().to_string(),
        "blob.bin".into(),
    );
    bad_cfg.expected_sha256_hex = Some("f".repeat(64));
    let bad_src = MediaSpillSource::open(bad_cfg, None).unwrap();
    loop {
        match bad_src.read_next_chunk(64 * 1024) {
            Ok(c) if !c.eof => continue,
            Ok(_) => panic!("expected DigestMismatch"),
            Err(err) => {
                assert!(matches!(err, MediaSpillError::DigestMismatch { .. }));
                assert_eq!(bad_src.state(), MediaSpillState::Failed);
                break;
            }
        }
    }

    // Source cancellation stops reads immediately.
    let cancel_src = MediaSpillSource::open(
        default_media_spill_source_config(
            "tx-src-cancel".into(),
            dir.path().display().to_string(),
            "blob.bin".into(),
        ),
        None,
    )
    .unwrap();
    assert_eq!(cancel_src.read_next_chunk(1024).unwrap().data.len(), 1024);
    assert!(cancel_src.cancel());
    assert!(!cancel_src.cancel());
    assert_eq!(cancel_src.state(), MediaSpillState::Canceled);
    assert_eq!(
        cancel_src.read_next_chunk(1024).unwrap_err(),
        MediaSpillError::Canceled
    );

    // Truncated source file mid-read triggers SizeMismatch.
    let trunc_path = dir.path().join("trunc.bin");
    std::fs::write(&trunc_path, vec![1u8; 4096]).unwrap();
    let t_src = MediaSpillSource::open(
        default_media_spill_source_config(
            "tx-trunc".into(),
            dir.path().display().to_string(),
            "trunc.bin".into(),
        ),
        None,
    )
    .unwrap();
    let _ = t_src.read_next_chunk(1024).unwrap();
    std::fs::OpenOptions::new()
        .write(true)
        .open(&trunc_path)
        .unwrap()
        .set_len(1024)
        .unwrap();
    assert!(matches!(
        t_src.read_next_chunk(1024).unwrap_err(),
        MediaSpillError::SizeMismatch {
            expected: 4096,
            actual: 1024,
        }
    ));
    assert_eq!(t_src.state(), MediaSpillState::Failed);

    // Growing source file mid-read triggers SizeMismatch.
    let grow_path = dir.path().join("grow.bin");
    std::fs::write(&grow_path, vec![2u8; 1024]).unwrap();
    let g_src = MediaSpillSource::open(
        default_media_spill_source_config(
            "tx-grow".into(),
            dir.path().display().to_string(),
            "grow.bin".into(),
        ),
        None,
    )
    .unwrap();
    std::fs::write(&grow_path, vec![2u8; 2048]).unwrap();
    assert!(matches!(
        g_src.read_next_chunk(4096).unwrap_err(),
        MediaSpillError::SizeMismatch {
            expected: 1024,
            actual: 2048,
        }
    ));
    assert_eq!(g_src.state(), MediaSpillState::Failed);

    // Late truncation after the last data chunk but before the EOF call must also fail with SizeMismatch.
    let late_path = dir.path().join("late_trunc.bin");
    std::fs::write(&late_path, vec![3u8; 2048]).unwrap();
    let l_src = MediaSpillSource::open(
        default_media_spill_source_config(
            "tx-late-trunc".into(),
            dir.path().display().to_string(),
            "late_trunc.bin".into(),
        ),
        None,
    )
    .unwrap();
    let first = l_src.read_next_chunk(4096).unwrap();
    assert_eq!(first.data.len(), 2048);
    assert!(!first.eof);
    std::fs::OpenOptions::new()
        .write(true)
        .open(&late_path)
        .unwrap()
        .set_len(1024)
        .unwrap();
    assert!(matches!(
        l_src.read_next_chunk(4096).unwrap_err(),
        MediaSpillError::SizeMismatch {
            expected: 2048,
            actual: 1024,
        }
    ));
    assert_eq!(l_src.state(), MediaSpillState::Failed);
}

#[cfg(not(unix))]
#[test]
fn non_unix_platforms_fail_closed_explicitly() {
    let dir = tempfile::tempdir().unwrap();
    let sink_err = MediaSpillSink::new(
        default_media_spill_sink_config(
            "tx-unsupported".into(),
            dir.path().display().to_string(),
            "a.bin".into(),
        ),
        None,
    )
    .err()
    .expect("non-Unix sink must fail closed");
    assert!(matches!(sink_err, MediaSpillError::InvalidConfig { .. }));

    let src_err = MediaSpillSource::open(
        default_media_spill_source_config(
            "tx-unsupported-src".into(),
            dir.path().display().to_string(),
            "a.bin".into(),
        ),
        None,
    )
    .err()
    .expect("non-Unix source must fail closed");
    assert!(matches!(src_err, MediaSpillError::InvalidConfig { .. }));
}
