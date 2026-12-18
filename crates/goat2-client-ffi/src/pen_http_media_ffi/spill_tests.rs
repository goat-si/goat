//! Deterministic unit and security tests for OPT-15 zero-copy media spill & progress callbacks.

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use sha2::{Digest, Sha256};

use super::spill_path::encode_hex_lower;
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

fn has_tmp_files(dir: &Path) -> bool {
    let Ok(entries) = std::fs::read_dir(dir) else {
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
    assert!(!has_tmp_files(&dir.path().join("items")));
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

    // Write first 32 KiB: still inline.
    sink.write_chunk(payload[..32 * 1024].to_vec()).unwrap();
    assert!(!sink.is_spilled());
    assert_eq!(sink.in_memory_bytes(), 32 * 1024);

    // Cross 64 KiB boundary -> triggers disk spill and drops inline RAM buffer to 0!
    clock.advance(20);
    sink.write_chunk(payload[32 * 1024..].to_vec()).unwrap();
    assert!(sink.is_spilled());
    assert_eq!(sink.in_memory_bytes(), 0);
    let tmp_path = sink.temp_path_for_test().expect("temp spill file exists");
    assert!(tmp_path.exists());
    assert!(!dir.path().join("media/2026/video.bin").exists());

    // Finalize atomically renames temp -> target and removes temp file.
    let receipt = sink.finalize().unwrap();
    assert!(receipt.spilled_to_disk);
    assert!(receipt.inline_bytes.is_none());
    assert_eq!(receipt.bytes_written, payload.len() as u64);
    assert_eq!(receipt.sha256_hex, expected_hash);
    assert!(!tmp_path.exists());

    let committed = Path::new(receipt.spilled_path.as_deref().unwrap());
    assert!(committed.exists());
    assert_eq!(std::fs::read(committed).unwrap(), payload);
    assert!(!has_tmp_files(&dir.path().join("media/2026")));

    // Verify progress reported spill transition and terminal completion.
    let updates = progress.take();
    assert!(updates.iter().any(|u| u.spilled_to_disk && !u.completed));
    let last = updates.last().expect("terminal update");
    assert!(last.completed);
    assert!(!last.canceled);
    assert_eq!(last.bytes_transferred, payload.len() as u64);
}

#[test]
fn sha256_and_size_mismatches_reject_commit_and_cleanup_temp_file() {
    let dir = tempfile::tempdir().unwrap();
    let payload = vec![0xAAu8; MEDIA_SPILL_THRESHOLD_BYTES as usize + 512];

    // Wrong SHA-256.
    let mut cfg = default_media_spill_sink_config(
        "tx-bad-sha".into(),
        dir.path().display().to_string(),
        "bad_sha.bin".into(),
    );
    cfg.expected_sha256_hex = Some("0".repeat(64));
    let sink = MediaSpillSink::new(cfg, None).unwrap();
    sink.write_chunk(payload.clone()).unwrap();
    let tmp = sink.temp_path_for_test().unwrap();
    assert!(tmp.exists());
    let err = sink.finalize().unwrap_err();
    assert!(matches!(err, MediaSpillError::DigestMismatch { .. }));
    assert!(
        !tmp.exists(),
        "temp file must be deleted on digest mismatch"
    );
    assert!(!dir.path().join("bad_sha.bin").exists());

    // Wrong expected size.
    let mut cfg = default_media_spill_sink_config(
        "tx-bad-size".into(),
        dir.path().display().to_string(),
        "bad_size.bin".into(),
    );
    cfg.expected_total_bytes = Some(payload.len() as u64 + 1);
    let sink = MediaSpillSink::new(cfg, None).unwrap();
    sink.write_chunk(payload).unwrap();
    let tmp = sink.temp_path_for_test().unwrap();
    let err = sink.finalize().unwrap_err();
    assert!(matches!(err, MediaSpillError::SizeMismatch { .. }));
    assert!(!tmp.exists(), "temp file must be deleted on size mismatch");
    assert!(!dir.path().join("bad_size.bin").exists());
}

#[test]
fn path_traversal_and_symlink_escapes_are_strictly_rejected() {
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
        // Symlinked directory pointing outside cache root.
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

        // Symlinked file pointing outside cache root.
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

#[test]
fn cancellation_and_drop_deterministically_clean_up_temp_files() {
    let dir = tempfile::tempdir().unwrap();
    let payload = vec![0x77u8; MEDIA_SPILL_THRESHOLD_BYTES as usize + 1024];

    // Explicit cancel.
    let progress = RecordingProgress::new(false);
    let cfg = default_media_spill_sink_config(
        "tx-cancel".into(),
        dir.path().display().to_string(),
        "cancel.bin".into(),
    );
    let sink = MediaSpillSink::new(cfg, Some(progress.clone())).unwrap();
    sink.write_chunk(payload.clone()).unwrap();
    let tmp = sink.temp_path_for_test().unwrap();
    assert!(tmp.exists());
    assert!(sink.cancel());
    assert!(!sink.cancel(), "second cancel is idempotent false");
    assert!(!tmp.exists(), "cancel must delete temp file immediately");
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

    // Drop mid-stream without finalize/cancel.
    let cfg = default_media_spill_sink_config(
        "tx-drop".into(),
        dir.path().display().to_string(),
        "dropped.bin".into(),
    );
    let tmp_dropped = {
        let sink = MediaSpillSink::new(cfg, None).unwrap();
        sink.write_chunk(payload).unwrap();
        let tmp = sink.temp_path_for_test().unwrap();
        assert!(tmp.exists());
        tmp
    };
    assert!(
        !tmp_dropped.exists(),
        "Drop must remove uncommitted temp file"
    );
    assert!(!dir.path().join("dropped.bin").exists());
}

#[test]
fn progress_callback_is_throttled_for_120hz_ui_and_catches_foreign_panics() {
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
    // 200 tiny 1 KiB writes at 1 ms cadence (200 KiB total): must NOT emit 200 callbacks!
    for _ in 0..200 {
        clock.advance(1);
        sink.write_chunk(vec![0x11u8; 1024]).unwrap();
    }
    let receipt = sink.finalize().unwrap();
    assert!(receipt.spilled_to_disk);

    let updates = progress.take();
    assert!(
        updates.len() >= 3 && updates.len() <= 20,
        "expected throttled updates (3..=20), got {}",
        updates.len()
    );
    assert!(updates.last().unwrap().completed);

    // Foreign callback panic is caught and counted without poisoning the sink.
    let panicking = RecordingProgress::new(true);
    let cfg = default_media_spill_sink_config(
        "tx-cb-panic".into(),
        dir.path().display().to_string(),
        "cb_panic.bin".into(),
    );
    let sink = MediaSpillSink::new(cfg, Some(panicking)).unwrap();
    sink.write_chunk(vec![0x55u8; 128]).unwrap();
    let receipt = sink.finalize().unwrap();
    assert_eq!(receipt.bytes_written, 128);
    assert_eq!(sink.callback_faults(), 1);
}

#[test]
fn spill_source_streams_bounded_chunks_verifies_sha256_and_supports_cancel() {
    let dir = tempfile::tempdir().unwrap();
    let payload: Vec<u8> = (0..150_000).map(|i| (i % 251) as u8).collect();
    let expected_hash = sha256_hex(&payload);
    std::fs::write(dir.path().join("blob.bin"), &payload).unwrap();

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

    // Digest mismatch detected on EOF.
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
                break;
            }
        }
    }

    // Cancellation stops reads immediately.
    let cancel_cfg = default_media_spill_source_config(
        "tx-src-cancel".into(),
        dir.path().display().to_string(),
        "blob.bin".into(),
    );
    let cancel_src = MediaSpillSource::open(cancel_cfg, None).unwrap();
    let first = cancel_src.read_next_chunk(1024).unwrap();
    assert_eq!(first.data.len(), 1024);
    assert!(cancel_src.cancel());
    assert_eq!(
        cancel_src.read_next_chunk(1024).unwrap_err(),
        MediaSpillError::Canceled
    );
}
