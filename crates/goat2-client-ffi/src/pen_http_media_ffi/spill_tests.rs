//! Deterministic unit, security, and race-confinement tests for OPT-15 zero-copy media spill.

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use sha2::{Digest, Sha256};

use super::spill_path::{STAGING_DIR_NAME, encode_hex_lower};
use super::spill_progress::ProgressClock;
use super::*;

struct FakeClock(AtomicU64);

impl FakeClock {
    fn new() -> Arc<Self> {
        Arc::new(Self(AtomicU64::new(0)))
    }

    fn advance(&self, ms: u64) {
        self.0.fetch_add(ms, Ordering::Relaxed);
    }
}

impl ProgressClock for FakeClock {
    fn now_ms(&self) -> u64 {
        self.0.load(Ordering::Relaxed)
    }
}

struct RecordingProgress {
    updates: Mutex<Vec<MediaProgressUpdate>>,
    panic_on_emit: bool,
}

impl RecordingProgress {
    fn new(panic_on_emit: bool) -> Arc<Self> {
        Arc::new(Self {
            updates: Mutex::new(Vec::new()),
            panic_on_emit,
        })
    }

    fn take(&self) -> Vec<MediaProgressUpdate> {
        self.updates.lock().unwrap().clone()
    }
}

impl MediaProgressCallback for RecordingProgress {
    fn on_progress(&self, update: MediaProgressUpdate) {
        self.updates.lock().unwrap().push(update);
        assert!(!self.panic_on_emit, "simulated foreign callback throw");
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    encode_hex_lower(&Sha256::digest(bytes))
}

fn has_staged_files(cache_root: &Path) -> bool {
    let Ok(entries) = std::fs::read_dir(cache_root.join(STAGING_DIR_NAME)) else {
        return false;
    };
    entries
        .flatten()
        .any(|e| e.file_name().to_string_lossy().starts_with(".spill-"))
}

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
    assert!(!dir.path().join("items/small.bin").exists());
    assert!(!has_staged_files(dir.path()));
}

#[test]
fn payload_over_64kib_spills_atomically_with_bounded_ram_and_sha256_proof() {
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

    let committed = Path::new(receipt.spilled_path.as_deref().unwrap());
    assert!(committed.exists());
    assert_eq!(std::fs::read(committed).unwrap(), payload);
    assert!(!has_staged_files(dir.path()));

    let updates = progress.take();
    assert!(updates.iter().any(|u| u.spilled_to_disk && !u.completed));
    let last = updates.last().expect("terminal update");
    assert!(last.completed);
    assert!(!last.canceled);
    assert_eq!(last.bytes_transferred, payload.len() as u64);
}

#[test]
fn staged_file_mutation_and_inode_replacement_are_rejected_before_publish() {
    let dir = tempfile::tempdir().unwrap();
    let payload = vec![0xABu8; MEDIA_SPILL_THRESHOLD_BYTES as usize + 1024];

    // 1. In-place mutation of the staged file on disk is caught by persisted FD SHA-256 verification.
    let cfg = default_media_spill_sink_config(
        "tx-mutate".into(),
        dir.path().display().to_string(),
        "mutated.bin".into(),
    );
    let sink = MediaSpillSink::new(cfg, None).unwrap();
    sink.write_chunk(payload.clone()).unwrap();
    let staged = sink.staged_path_for_test().unwrap();
    let mut tampered = payload.clone();
    tampered[0] ^= 0xFF;
    std::fs::write(&staged, &tampered).unwrap();

    let err = sink.finalize().unwrap_err();
    assert!(
        matches!(err, MediaSpillError::DigestMismatch { .. }),
        "{err:?}"
    );
    assert_eq!(sink.state(), MediaSpillState::Failed);
    assert!(!dir.path().join("mutated.bin").exists());
    assert!(!staged.exists(), "tampered staged file must be cleaned up");

    // 2. Replacing the staged directory entry with a different inode (even identical bytes) is rejected.
    let cfg2 = default_media_spill_sink_config(
        "tx-swap".into(),
        dir.path().display().to_string(),
        "swapped.bin".into(),
    );
    let sink2 = MediaSpillSink::new(cfg2, None).unwrap();
    sink2.write_chunk(payload.clone()).unwrap();
    let staged2 = sink2.staged_path_for_test().unwrap();
    let decoy = dir.path().join("decoy.bin");
    std::fs::write(&decoy, &payload).unwrap();
    std::fs::rename(&decoy, &staged2).unwrap();

    let err2 = sink2.finalize().unwrap_err();
    assert!(
        matches!(err2, MediaSpillError::PathEscape { .. }),
        "{err2:?}"
    );
    assert_eq!(sink2.state(), MediaSpillState::Failed);
    assert!(!dir.path().join("swapped.bin").exists());
    assert!(
        staged2.exists(),
        "identity-checked cleanup must never delete a foreign substituted inode"
    );
}

#[test]
fn path_traversal_reserved_spill_names_and_symlink_escapes_are_rejected() {
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let outside_secret = outside.path().join("secret.bin");
    std::fs::write(&outside_secret, b"top-secret").unwrap();

    for bad_rel in [
        "",
        "../escape.bin",
        "sub/../../escape.bin",
        "/etc/passwd",
        "\\windows\\system.ini",
        "C:evil.bin",
        "a/./b.bin",
        "a//b.bin",
        "bad\0name.bin",
        "bad\nname.bin",
        ".spill-abc.tmp",
        ".spill-stage/secret.tmp",
        "sub/.spill-hidden.bin",
    ] {
        let cfg = default_media_spill_sink_config(
            "tx-trav".into(),
            root.path().display().to_string(),
            bad_rel.into(),
        );
        let err = MediaSpillSink::new(cfg, None).err().expect("must reject");
        assert!(
            matches!(
                err,
                MediaSpillError::InvalidPath { .. } | MediaSpillError::PathEscape { .. }
            ),
            "unexpected error for {bad_rel:?}: {err:?}"
        );

        let src_cfg = default_media_spill_source_config(
            "tx-src-trav".into(),
            root.path().display().to_string(),
            bad_rel.into(),
        );
        let err = MediaSpillSource::open(src_cfg, None)
            .err()
            .expect("must reject");
        assert!(
            matches!(
                err,
                MediaSpillError::InvalidPath { .. } | MediaSpillError::PathEscape { .. }
            ),
            "unexpected source error for {bad_rel:?}: {err:?}"
        );
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        symlink(outside.path(), root.path().join("linkdir")).unwrap();
        let cfg = default_media_spill_sink_config(
            "tx-sym-dir".into(),
            root.path().display().to_string(),
            "linkdir/pwn.bin".into(),
        );
        assert!(matches!(
            MediaSpillSink::new(cfg, None).err(),
            Some(MediaSpillError::PathEscape { .. })
        ));

        symlink(&outside_secret, root.path().join("linkfile.bin")).unwrap();
        let cfg = default_media_spill_sink_config(
            "tx-sym-file".into(),
            root.path().display().to_string(),
            "linkfile.bin".into(),
        );
        assert!(matches!(
            MediaSpillSink::new(cfg, None).err(),
            Some(MediaSpillError::PathEscape { .. })
        ));

        let src_cfg = default_media_spill_source_config(
            "tx-sym-read".into(),
            root.path().display().to_string(),
            "linkfile.bin".into(),
        );
        assert!(matches!(
            MediaSpillSource::open(src_cfg, None).err(),
            Some(MediaSpillError::PathEscape { .. })
        ));
    }
}

#[cfg(unix)]
#[test]
fn concurrent_root_replacement_cannot_redirect_publish_cancel_drop_or_read() {
    use std::os::unix::fs::symlink;

    let base = tempfile::tempdir().unwrap();
    let payload = vec![0x5Au8; MEDIA_SPILL_THRESHOLD_BYTES as usize + 2048];

    // 1. Write & finalize after cache_root is moved and replaced with a symlink to `outside`.
    let root_a = base.path().join("root_a");
    let moved_a = base.path().join("moved_a");
    let outside_a = base.path().join("outside_a");
    std::fs::create_dir_all(&root_a).unwrap();
    std::fs::create_dir_all(&outside_a).unwrap();

    let cfg = default_media_spill_sink_config(
        "tx-race-pub".into(),
        root_a.display().to_string(),
        "nested/out.bin".into(),
    );
    let sink = MediaSpillSink::new(cfg, None).unwrap();
    sink.write_chunk(payload.clone()).unwrap();
    std::fs::rename(&root_a, &moved_a).unwrap();
    symlink(&outside_a, &root_a).unwrap();

    let receipt = sink.finalize().unwrap();
    assert!(receipt.spilled_to_disk);
    assert_eq!(
        std::fs::read(moved_a.join("nested/out.bin")).unwrap(),
        payload
    );
    assert!(!outside_a.join("nested/out.bin").exists());

    // 2. Cancel & drop after cache_root swap clean up only inside the original pinned staging dir.
    let root_b = base.path().join("root_b");
    let moved_b = base.path().join("moved_b");
    let outside_b = base.path().join("outside_b");
    std::fs::create_dir_all(&root_b).unwrap();
    std::fs::create_dir_all(&outside_b).unwrap();

    let cfg_cancel = default_media_spill_sink_config(
        "tx-race-cancel".into(),
        root_b.display().to_string(),
        "c.bin".into(),
    );
    let cfg_drop = default_media_spill_sink_config(
        "tx-race-drop".into(),
        root_b.display().to_string(),
        "d.bin".into(),
    );
    let sink_c = MediaSpillSink::new(cfg_cancel, None).unwrap();
    let sink_d = MediaSpillSink::new(cfg_drop, None).unwrap();
    sink_c.write_chunk(payload.clone()).unwrap();
    sink_d.write_chunk(payload.clone()).unwrap();

    std::fs::rename(&root_b, &moved_b).unwrap();
    symlink(&outside_b, &root_b).unwrap();

    assert!(sink_c.cancel());
    drop(sink_d);
    assert!(!has_staged_files(&moved_b));
    assert!(!outside_b.join("c.bin").exists());

    // 3. Read source remains pinned to the original file even after root swap.
    let src_cfg = default_media_spill_source_config(
        "tx-race-read".into(),
        moved_a.display().to_string(),
        "nested/out.bin".into(),
    );
    let src = MediaSpillSource::open(src_cfg, None).unwrap();
    let moved_a2 = base.path().join("moved_a2");
    std::fs::rename(&moved_a, &moved_a2).unwrap();
    symlink(&outside_a, &moved_a).unwrap();

    let mut read_back = Vec::new();
    loop {
        let ch = src.read_next_chunk(32 * 1024).unwrap();
        if ch.eof {
            break;
        }
        read_back.extend_from_slice(&ch.data);
    }
    assert_eq!(read_back, payload);
}

#[test]
fn cancellation_drop_reentrant_callback_and_throttling_behave_deterministically() {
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
    let receipt = sink.finalize().unwrap();
    assert!(receipt.spilled_to_disk);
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

    // Foreign callback panic is caught and counted without poisoning the sink.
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

#[test]
fn spill_source_verifies_sha256_detects_truncation_and_growth_and_cancels() {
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
        collected.extend_from_slice(&chunk.data);
    }
    assert_eq!(collected, payload);
    assert_eq!(final_hash.as_deref(), Some(expected_hash.as_str()));
    assert!(progress.take().last().unwrap().completed);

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
}
