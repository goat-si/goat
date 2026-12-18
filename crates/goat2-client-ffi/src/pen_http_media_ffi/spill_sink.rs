//! OPT-15 zero-copy streaming media spill sink (`MediaSpillSink`).
//!
//! Payloads `<= spill_threshold_bytes` (default 64 KiB) stay in a bounded inline buffer;
//! payloads exceeding the threshold automatically spill to a hidden temp file inside a pinned
//! cache root, releasing the inline buffer to keep mobile RAM bounded. On `finalize()`, the
//! sink verifies expected size and SHA-256 digest before atomically renaming the temp file
//! into place. Errors, cancellation, and `Drop` deterministically remove any temp file.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::panic::AssertUnwindSafe;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use sha2::{Digest, Sha256};

use super::spill_path::{PinnedCacheRoot, encode_hex_lower, normalize_expected_sha256};
use super::spill_progress::{
    DEFAULT_PROGRESS_MIN_BYTES, DEFAULT_PROGRESS_MIN_INTERVAL_MS, MediaProgressCallback,
    MonotonicProgressClock, PendingProgress, ProgressClock, ProgressThrottler, deliver_progress,
};
use super::spill_types::{
    DEFAULT_MEDIA_SPILL_MAX_BYTES, HARD_MEDIA_SPILL_MAX_BYTES, MAX_MEDIA_SPILL_THRESHOLD_BYTES,
    MEDIA_SPILL_MAX_CHUNK_BYTES, MEDIA_SPILL_THRESHOLD_BYTES, MediaSpillError, MediaSpillReceipt,
    MediaSpillSinkConfig, MediaSpillState, validate_transfer_id,
};

/// Bounded disk write buffer size (64 KiB).
const SPILL_IO_BUF_BYTES: usize = 64 * 1024;

enum Storage {
    Inline(Vec<u8>),
    Spilled {
        writer: BufWriter<File>,
        temp_path: PathBuf,
    },
    Closed,
}

struct SinkInner {
    transfer_id: String,
    root: PinnedCacheRoot,
    relative_target_path: String,
    pinned_parent: PathBuf,
    spill_threshold: u64,
    max_bytes: u64,
    always_persist_file: bool,
    expected_total_bytes: Option<u64>,
    expected_sha256_hex: Option<String>,
    state: MediaSpillState,
    bytes_written: u64,
    hasher: Sha256,
    storage: Storage,
    progress: ProgressThrottler,
}

impl SinkInner {
    fn is_spilled(&self) -> bool {
        matches!(self.storage, Storage::Spilled { .. })
    }

    fn in_memory_bytes(&self) -> u64 {
        match &self.storage {
            Storage::Inline(buf) => buf.len() as u64,
            Storage::Spilled { .. } | Storage::Closed => 0,
        }
    }

    /// Drops any open handle and removes the temp file if one exists.
    fn cleanup_storage(&mut self) {
        let prev = std::mem::replace(&mut self.storage, Storage::Closed);
        if let Storage::Spilled { writer, temp_path } = prev {
            drop(writer);
            let _ = std::fs::remove_file(&temp_path);
        }
    }

    fn spill_inline_to_temp(&mut self) -> Result<(), MediaSpillError> {
        let (temp_path, file) = self.root.create_temp_file(&self.pinned_parent)?;
        let mut writer = BufWriter::with_capacity(SPILL_IO_BUF_BYTES, file);
        let inline_bytes = match &mut self.storage {
            Storage::Inline(buf) => std::mem::take(buf),
            _ => Vec::new(),
        };
        if !inline_bytes.is_empty()
            && let Err(e) = writer.write_all(&inline_bytes)
        {
            drop(writer);
            let _ = std::fs::remove_file(&temp_path);
            self.state = MediaSpillState::Failed;
            self.storage = Storage::Closed;
            return Err(MediaSpillError::Io {
                reason: format!("flush inline buffer to spill file: {}", e.kind()),
            });
        }
        // Explicitly release the inline buffer allocation.
        drop(inline_bytes);
        self.storage = Storage::Spilled { writer, temp_path };
        Ok(())
    }

    fn write_chunk(&mut self, chunk: &[u8]) -> Result<Option<PendingProgress>, MediaSpillError> {
        match self.state {
            MediaSpillState::Active => {}
            MediaSpillState::Canceled => return Err(MediaSpillError::Canceled),
            MediaSpillState::Finalized | MediaSpillState::Failed => {
                return Err(MediaSpillError::AlreadyClosed);
            }
        }

        let chunk_len = chunk.len() as u64;
        if chunk_len > MEDIA_SPILL_MAX_CHUNK_BYTES {
            self.cleanup_storage();
            self.state = MediaSpillState::Failed;
            return Err(MediaSpillError::ChunkTooLarge {
                bytes: chunk_len,
                max: MEDIA_SPILL_MAX_CHUNK_BYTES,
            });
        }

        let next_total =
            self.bytes_written
                .checked_add(chunk_len)
                .ok_or(MediaSpillError::PayloadTooLarge {
                    bytes: u64::MAX,
                    max: self.max_bytes,
                })?;
        if next_total > self.max_bytes {
            self.cleanup_storage();
            self.state = MediaSpillState::Failed;
            return Err(MediaSpillError::PayloadTooLarge {
                bytes: next_total,
                max: self.max_bytes,
            });
        }

        if chunk.is_empty() {
            return Ok(None);
        }

        if !self.is_spilled() && next_total > self.spill_threshold {
            self.spill_inline_to_temp()?;
        }

        match &mut self.storage {
            Storage::Inline(buf) => buf.extend_from_slice(chunk),
            Storage::Spilled { writer, .. } => {
                if let Err(e) = writer.write_all(chunk) {
                    self.cleanup_storage();
                    self.state = MediaSpillState::Failed;
                    return Err(MediaSpillError::Io {
                        reason: format!("write spill chunk: {}", e.kind()),
                    });
                }
            }
            Storage::Closed => return Err(MediaSpillError::AlreadyClosed),
        }

        self.hasher.update(chunk);
        self.bytes_written = next_total;
        Ok(self
            .progress
            .maybe_emit(self.bytes_written, self.is_spilled()))
    }

    fn finalize(
        &mut self,
    ) -> Result<(MediaSpillReceipt, Option<PendingProgress>), MediaSpillError> {
        match self.state {
            MediaSpillState::Active => {}
            MediaSpillState::Canceled => return Err(MediaSpillError::Canceled),
            MediaSpillState::Finalized | MediaSpillState::Failed => {
                return Err(MediaSpillError::AlreadyClosed);
            }
        }

        if let Some(expected) = self.expected_total_bytes
            && self.bytes_written != expected
        {
            self.cleanup_storage();
            self.state = MediaSpillState::Failed;
            return Err(MediaSpillError::SizeMismatch {
                expected,
                actual: self.bytes_written,
            });
        }

        let digest = encode_hex_lower(&self.hasher.clone().finalize());
        if let Some(expected) = &self.expected_sha256_hex
            && &digest != expected
        {
            let expected = expected.clone();
            self.cleanup_storage();
            self.state = MediaSpillState::Failed;
            return Err(MediaSpillError::DigestMismatch {
                expected,
                actual: digest,
            });
        }

        if !self.is_spilled() && self.always_persist_file {
            self.spill_inline_to_temp()?;
        }

        let prev = std::mem::replace(&mut self.storage, Storage::Closed);
        match prev {
            Storage::Inline(bytes) => {
                self.state = MediaSpillState::Finalized;
                let pending = self
                    .progress
                    .emit_terminal(self.bytes_written, false, true, false);
                Ok((
                    MediaSpillReceipt {
                        transfer_id: self.transfer_id.clone(),
                        bytes_written: self.bytes_written,
                        sha256_hex: digest,
                        spilled_to_disk: false,
                        spilled_path: None,
                        inline_bytes: Some(bytes),
                    },
                    pending,
                ))
            }
            Storage::Spilled {
                mut writer,
                temp_path,
            } => {
                if let Err(e) = writer.flush() {
                    drop(writer);
                    let _ = std::fs::remove_file(&temp_path);
                    self.state = MediaSpillState::Failed;
                    return Err(MediaSpillError::Io {
                        reason: format!("flush spill file: {}", e.kind()),
                    });
                }
                let file = match writer.into_inner() {
                    Ok(f) => f,
                    Err(e) => {
                        let kind = e.error().kind();
                        drop(e);
                        let _ = std::fs::remove_file(&temp_path);
                        self.state = MediaSpillState::Failed;
                        return Err(MediaSpillError::Io {
                            reason: format!("finish spill buffer: {kind}"),
                        });
                    }
                };
                if let Err(e) = file.sync_all() {
                    drop(file);
                    let _ = std::fs::remove_file(&temp_path);
                    self.state = MediaSpillState::Failed;
                    return Err(MediaSpillError::Io {
                        reason: format!("sync spill file: {}", e.kind()),
                    });
                }
                drop(file);

                let target_path = match self.root.verify_commit_target(&self.relative_target_path) {
                    Ok(p) => p,
                    Err(err) => {
                        let _ = std::fs::remove_file(&temp_path);
                        self.state = MediaSpillState::Failed;
                        return Err(err);
                    }
                };
                if let Err(e) = std::fs::rename(&temp_path, &target_path) {
                    let _ = std::fs::remove_file(&temp_path);
                    self.state = MediaSpillState::Failed;
                    return Err(MediaSpillError::Io {
                        reason: format!("atomic commit rename: {}", e.kind()),
                    });
                }

                self.state = MediaSpillState::Finalized;
                let pending = self
                    .progress
                    .emit_terminal(self.bytes_written, true, true, false);
                Ok((
                    MediaSpillReceipt {
                        transfer_id: self.transfer_id.clone(),
                        bytes_written: self.bytes_written,
                        sha256_hex: digest,
                        spilled_to_disk: true,
                        spilled_path: Some(target_path.to_string_lossy().into_owned()),
                        inline_bytes: None,
                    },
                    pending,
                ))
            }
            Storage::Closed => Err(MediaSpillError::AlreadyClosed),
        }
    }

    fn cancel(&mut self) -> (bool, Option<PendingProgress>) {
        if self.state != MediaSpillState::Active {
            return (false, None);
        }
        let was_spilled = self.is_spilled();
        self.cleanup_storage();
        self.state = MediaSpillState::Canceled;
        let pending = self
            .progress
            .emit_terminal(self.bytes_written, was_spilled, false, true);
        (true, pending)
    }
}

impl Drop for SinkInner {
    fn drop(&mut self) {
        self.cleanup_storage();
    }
}

/// Zero-copy streaming media sink that spills payloads > 64 KiB to a pinned cache root.
#[derive(uniffi::Object)]
pub struct MediaSpillSink {
    inner: Mutex<SinkInner>,
    callback_faults: AtomicU64,
}

impl MediaSpillSink {
    pub(super) fn with_clock(
        config: MediaSpillSinkConfig,
        progress: Option<Arc<dyn MediaProgressCallback>>,
        clock: Arc<dyn ProgressClock>,
    ) -> Result<Arc<Self>, MediaSpillError> {
        validate_transfer_id(&config.transfer_id)?;
        let spill_threshold = config
            .spill_threshold_bytes
            .unwrap_or(MEDIA_SPILL_THRESHOLD_BYTES);
        if spill_threshold > MAX_MEDIA_SPILL_THRESHOLD_BYTES {
            return Err(MediaSpillError::InvalidConfig {
                reason: format!(
                    "spill_threshold_bytes must be <= {MAX_MEDIA_SPILL_THRESHOLD_BYTES}"
                ),
            });
        }
        let max_bytes = config.max_bytes.unwrap_or(DEFAULT_MEDIA_SPILL_MAX_BYTES);
        if max_bytes == 0 || max_bytes > HARD_MEDIA_SPILL_MAX_BYTES {
            return Err(MediaSpillError::InvalidConfig {
                reason: format!("max_bytes must be 1..={HARD_MEDIA_SPILL_MAX_BYTES}"),
            });
        }
        if let Some(expected) = config.expected_total_bytes
            && expected > max_bytes
        {
            return Err(MediaSpillError::PayloadTooLarge {
                bytes: expected,
                max: max_bytes,
            });
        }

        let expected_sha256_hex = normalize_expected_sha256(config.expected_sha256_hex)?;
        let root = PinnedCacheRoot::pin(&config.cache_root)?;
        let (pinned_parent, _target) = root.prepare_write_target(&config.relative_target_path)?;

        let min_interval_ms = config
            .progress_min_interval_ms
            .unwrap_or(DEFAULT_PROGRESS_MIN_INTERVAL_MS);
        let min_bytes = config
            .progress_min_bytes
            .unwrap_or(DEFAULT_PROGRESS_MIN_BYTES);

        let throttler = ProgressThrottler::new(
            config.transfer_id.clone(),
            config.expected_total_bytes,
            progress,
            clock,
            min_interval_ms,
            min_bytes,
        );

        Ok(Arc::new(Self {
            inner: Mutex::new(SinkInner {
                transfer_id: config.transfer_id,
                root,
                relative_target_path: config.relative_target_path,
                pinned_parent,
                spill_threshold,
                max_bytes,
                always_persist_file: config.always_persist_file,
                expected_total_bytes: config.expected_total_bytes,
                expected_sha256_hex,
                state: MediaSpillState::Active,
                bytes_written: 0,
                hasher: Sha256::new(),
                storage: Storage::Inline(Vec::new()),
                progress: throttler,
            }),
            callback_faults: AtomicU64::new(0),
        }))
    }

    #[cfg(test)]
    pub(super) fn temp_path_for_test(&self) -> Option<PathBuf> {
        let guard = self.inner.lock().ok()?;
        match &guard.storage {
            Storage::Spilled { temp_path, .. } => Some(temp_path.clone()),
            _ => None,
        }
    }
}

#[uniffi::export]
impl MediaSpillSink {
    #[uniffi::constructor]
    pub fn new(
        config: MediaSpillSinkConfig,
        progress: Option<Arc<dyn MediaProgressCallback>>,
    ) -> Result<Arc<Self>, MediaSpillError> {
        match std::panic::catch_unwind(AssertUnwindSafe(|| {
            Self::with_clock(config, progress, MonotonicProgressClock::new())
        })) {
            Ok(res) => res,
            Err(_) => Err(MediaSpillError::Internal),
        }
    }

    /// Appends a bounded chunk of bytes, spilling to disk transparently past the threshold.
    pub fn write_chunk(&self, chunk: Vec<u8>) -> Result<u64, MediaSpillError> {
        let outcome = std::panic::catch_unwind(AssertUnwindSafe(|| {
            let (written, pending) = {
                let mut guard = self.inner.lock().map_err(|_| MediaSpillError::Poisoned)?;
                let pending = guard.write_chunk(&chunk)?;
                (guard.bytes_written, pending)
            };
            deliver_progress(pending, &self.callback_faults);
            Ok(written)
        }));
        match outcome {
            Ok(res) => res,
            Err(_) => Err(MediaSpillError::Internal),
        }
    }

    /// Verifies expected size and SHA-256 digest and atomically commits spilled payloads.
    pub fn finalize(&self) -> Result<MediaSpillReceipt, MediaSpillError> {
        let outcome = std::panic::catch_unwind(AssertUnwindSafe(|| {
            let (receipt, pending) = {
                let mut guard = self.inner.lock().map_err(|_| MediaSpillError::Poisoned)?;
                guard.finalize()?
            };
            deliver_progress(pending, &self.callback_faults);
            Ok(receipt)
        }));
        match outcome {
            Ok(res) => res,
            Err(_) => Err(MediaSpillError::Internal),
        }
    }

    /// Cancels the transfer and removes any temp spill file immediately. Idempotent.
    pub fn cancel(&self) -> bool {
        std::panic::catch_unwind(AssertUnwindSafe(|| {
            let (canceled, pending) = match self.inner.lock() {
                Ok(mut guard) => guard.cancel(),
                Err(_) => return false,
            };
            deliver_progress(pending, &self.callback_faults);
            canceled
        }))
        .unwrap_or(false)
    }

    pub fn bytes_written(&self) -> u64 {
        std::panic::catch_unwind(AssertUnwindSafe(|| {
            self.inner.lock().map(|g| g.bytes_written).unwrap_or(0)
        }))
        .unwrap_or(0)
    }

    pub fn is_spilled(&self) -> bool {
        std::panic::catch_unwind(AssertUnwindSafe(|| {
            self.inner.lock().map(|g| g.is_spilled()).unwrap_or(false)
        }))
        .unwrap_or(false)
    }

    /// Current inline buffer size in bytes (drops to `0` as soon as the sink spills to disk).
    pub fn in_memory_bytes(&self) -> u64 {
        std::panic::catch_unwind(AssertUnwindSafe(|| {
            self.inner.lock().map(|g| g.in_memory_bytes()).unwrap_or(0)
        }))
        .unwrap_or(0)
    }

    pub fn state(&self) -> MediaSpillState {
        std::panic::catch_unwind(AssertUnwindSafe(|| {
            self.inner
                .lock()
                .map(|g| g.state)
                .unwrap_or(MediaSpillState::Failed)
        }))
        .unwrap_or(MediaSpillState::Failed)
    }

    pub fn callback_faults(&self) -> u64 {
        self.callback_faults.load(Ordering::Relaxed)
    }
}
