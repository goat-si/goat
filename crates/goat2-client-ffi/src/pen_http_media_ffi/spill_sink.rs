//! OPT-15 zero-copy streaming media spill sink (`MediaSpillSink`).
//!
//! Payloads `<= spill_threshold_bytes` (default 64 KiB) stay in a bounded inline buffer;
//! payloads exceeding the threshold automatically spill into a private `.spill-stage` directory
//! pinned via kernel directory descriptors, releasing the inline buffer to keep mobile RAM
//! bounded. On `finalize()`, the sink verifies the persisted file descriptor's length and SHA-256
//! digest directly from disk and binds that exact file identity (`dev, ino`) across `renameat`
//! publication. Errors, cancellation, and `Drop` deterministically unlink only our identity-matched
//! staging file.

use std::fs::File;
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};
use std::panic::AssertUnwindSafe;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use sha2::{Digest, Sha256};

use super::spill_dirfd::{DirFd, FileIdentity, file_identity};
use super::spill_path::{PinnedCacheRoot, encode_hex_lower, normalize_expected_sha256};
use super::spill_progress::{
    DEFAULT_PROGRESS_MIN_BYTES, DEFAULT_PROGRESS_MIN_INTERVAL_MS, MediaProgressCallback,
    MediaProgressUpdate, MonotonicProgressClock, ProgressClock, ProgressDispatcher,
    ProgressThrottler,
};
use super::spill_types::{
    DEFAULT_MEDIA_SPILL_MAX_BYTES, HARD_MEDIA_SPILL_MAX_BYTES, MAX_MEDIA_SPILL_THRESHOLD_BYTES,
    MEDIA_SPILL_MAX_CHUNK_BYTES, MEDIA_SPILL_THRESHOLD_BYTES, MediaSpillError, MediaSpillReceipt,
    MediaSpillSinkConfig, MediaSpillState, validate_transfer_id,
};

/// Bounded disk I/O buffer size (64 KiB) for both writing and persisted-FD SHA-256 verification.
const SPILL_IO_BUF_BYTES: usize = 64 * 1024;

enum Storage {
    Inline(Vec<u8>),
    Spilled {
        writer: BufWriter<File>,
        temp_name: String,
        identity: FileIdentity,
    },
    Closed,
}

struct SinkInner {
    transfer_id: String,
    root: PinnedCacheRoot,
    target_parent: DirFd,
    target_name: String,
    display_target_path: PathBuf,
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

    /// Drops any open handle and unlinks the staged file inside `.spill-stage` if its kernel
    /// identity still matches ours.
    fn cleanup_storage(&mut self) {
        let prev = std::mem::replace(&mut self.storage, Storage::Closed);
        if let Storage::Spilled {
            writer,
            temp_name,
            identity,
        } = prev
        {
            drop(writer);
            self.root.cleanup_staged_file(&temp_name, identity);
        }
    }

    /// Centralized terminal failure transition so no failed operation can leave the sink `Active`.
    fn fail(&mut self, err: MediaSpillError) -> MediaSpillError {
        self.cleanup_storage();
        self.state = MediaSpillState::Failed;
        err
    }

    fn spill_inline_to_stage(&mut self) -> Result<(), MediaSpillError> {
        let (temp_name, file, identity) = match self.root.create_staged_file() {
            Ok(staged) => staged,
            Err(err) => return Err(self.fail(err)),
        };
        let mut writer = BufWriter::with_capacity(SPILL_IO_BUF_BYTES, file);
        let inline_bytes = match &mut self.storage {
            Storage::Inline(buf) => std::mem::take(buf),
            _ => Vec::new(),
        };
        if !inline_bytes.is_empty()
            && let Err(e) = writer.write_all(&inline_bytes)
        {
            drop(writer);
            self.root.cleanup_staged_file(&temp_name, identity);
            return Err(self.fail(MediaSpillError::Io {
                reason: format!("flush inline buffer to staging file: {}", e.kind()),
            }));
        }
        drop(inline_bytes);
        self.storage = Storage::Spilled {
            writer,
            temp_name,
            identity,
        };
        Ok(())
    }

    fn write_chunk(
        &mut self,
        chunk: &[u8],
    ) -> Result<Option<MediaProgressUpdate>, MediaSpillError> {
        match self.state {
            MediaSpillState::Active => {}
            MediaSpillState::Canceled => return Err(MediaSpillError::Canceled),
            MediaSpillState::Finalized | MediaSpillState::Failed => {
                return Err(MediaSpillError::AlreadyClosed);
            }
        }

        let chunk_len = chunk.len() as u64;
        if chunk_len > MEDIA_SPILL_MAX_CHUNK_BYTES {
            return Err(self.fail(MediaSpillError::ChunkTooLarge {
                bytes: chunk_len,
                max: MEDIA_SPILL_MAX_CHUNK_BYTES,
            }));
        }

        let Some(next_total) = self.bytes_written.checked_add(chunk_len) else {
            return Err(self.fail(MediaSpillError::PayloadTooLarge {
                bytes: u64::MAX,
                max: self.max_bytes,
            }));
        };
        if next_total > self.max_bytes {
            return Err(self.fail(MediaSpillError::PayloadTooLarge {
                bytes: next_total,
                max: self.max_bytes,
            }));
        }

        if chunk.is_empty() {
            return Ok(None);
        }

        if !self.is_spilled() && next_total > self.spill_threshold {
            self.spill_inline_to_stage()?;
        }

        match &mut self.storage {
            Storage::Inline(buf) => buf.extend_from_slice(chunk),
            Storage::Spilled { writer, .. } => {
                if let Err(e) = writer.write_all(chunk) {
                    return Err(self.fail(MediaSpillError::Io {
                        reason: format!("write spill chunk: {}", e.kind()),
                    }));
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
    ) -> Result<(MediaSpillReceipt, Option<MediaProgressUpdate>), MediaSpillError> {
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
            return Err(self.fail(MediaSpillError::SizeMismatch {
                expected,
                actual: self.bytes_written,
            }));
        }

        let stream_digest = encode_hex_lower(&self.hasher.clone().finalize());
        if let Some(expected) = self.expected_sha256_hex.clone()
            && stream_digest != expected
        {
            return Err(self.fail(MediaSpillError::DigestMismatch {
                expected,
                actual: stream_digest,
            }));
        }

        if !self.is_spilled() && self.always_persist_file {
            self.spill_inline_to_stage()?;
        }

        let prev = std::mem::replace(&mut self.storage, Storage::Closed);
        match prev {
            Storage::Inline(bytes) => {
                self.state = MediaSpillState::Finalized;
                let update = self
                    .progress
                    .emit_terminal(self.bytes_written, false, true, false);
                Ok((
                    MediaSpillReceipt {
                        transfer_id: self.transfer_id.clone(),
                        bytes_written: self.bytes_written,
                        sha256_hex: stream_digest,
                        spilled_to_disk: false,
                        spilled_path: None,
                        inline_bytes: Some(bytes),
                    },
                    update,
                ))
            }
            Storage::Spilled {
                mut writer,
                temp_name,
                identity,
            } => {
                let res = self.verify_and_publish_staged(
                    &mut writer,
                    &temp_name,
                    identity,
                    &stream_digest,
                );
                match res {
                    Ok(()) => {
                        drop(writer);
                        self.state = MediaSpillState::Finalized;
                        let update =
                            self.progress
                                .emit_terminal(self.bytes_written, true, true, false);
                        Ok((
                            MediaSpillReceipt {
                                transfer_id: self.transfer_id.clone(),
                                bytes_written: self.bytes_written,
                                sha256_hex: stream_digest,
                                spilled_to_disk: true,
                                spilled_path: Some(
                                    self.display_target_path.to_string_lossy().into_owned(),
                                ),
                                inline_bytes: None,
                            },
                            update,
                        ))
                    }
                    Err(err) => {
                        drop(writer);
                        self.root.cleanup_staged_file(&temp_name, identity);
                        self.state = MediaSpillState::Failed;
                        Err(err)
                    }
                }
            }
            Storage::Closed => Err(MediaSpillError::AlreadyClosed),
        }
    }

    /// Flushes, syncs, verifies persisted length & SHA-256 directly through the held staging file
    /// descriptor, and binds that verified inode across atomic `renameat` publication.
    fn verify_and_publish_staged(
        &self,
        writer: &mut BufWriter<File>,
        temp_name: &str,
        identity: FileIdentity,
        expected_stream_digest: &str,
    ) -> Result<(), MediaSpillError> {
        writer.flush().map_err(|e| MediaSpillError::Io {
            reason: format!("flush staging file: {}", e.kind()),
        })?;
        let file = writer.get_mut();
        file.sync_all().map_err(|e| MediaSpillError::Io {
            reason: format!("sync staging file: {}", e.kind()),
        })?;

        let (fd_id, fd_len) = file_identity(file)?;
        if fd_id != identity {
            return Err(MediaSpillError::PathEscape {
                reason: "staging file identity mismatch".into(),
            });
        }
        if fd_len != self.bytes_written {
            return Err(MediaSpillError::SizeMismatch {
                expected: self.bytes_written,
                actual: fd_len,
            });
        }

        // Authenticate the persisted bytes on disk through the exact open descriptor before rename.
        let (persisted_len, persisted_digest) = hash_persisted_fd(file)?;
        if persisted_len != self.bytes_written {
            return Err(MediaSpillError::SizeMismatch {
                expected: self.bytes_written,
                actual: persisted_len,
            });
        }
        if persisted_digest != expected_stream_digest {
            return Err(MediaSpillError::DigestMismatch {
                expected: expected_stream_digest.to_owned(),
                actual: persisted_digest,
            });
        }

        // Keep `file` open across `renameat` and post-rename identity check so the inode cannot be
        // reused mid-publication.
        self.root.publish_staged_file(
            temp_name,
            identity,
            &self.target_parent,
            &self.target_name,
        )?;
        let (post_id, post_len) = file_identity(file)?;
        if post_id != identity || post_len != self.bytes_written {
            return Err(MediaSpillError::DigestMismatch {
                expected: expected_stream_digest.to_owned(),
                actual: "modified-during-publish".into(),
            });
        }
        Ok(())
    }

    fn cancel(&mut self) -> (bool, Option<MediaProgressUpdate>) {
        if self.state != MediaSpillState::Active {
            return (false, None);
        }
        let was_spilled = self.is_spilled();
        self.cleanup_storage();
        self.state = MediaSpillState::Canceled;
        let update = self
            .progress
            .emit_terminal(self.bytes_written, was_spilled, false, true);
        (true, update)
    }
}

impl Drop for SinkInner {
    fn drop(&mut self) {
        self.cleanup_storage();
    }
}

fn hash_persisted_fd(file: &mut File) -> Result<(u64, String), MediaSpillError> {
    file.seek(SeekFrom::Start(0))
        .map_err(|e| MediaSpillError::Io {
            reason: format!("seek staging file for verification: {}", e.kind()),
        })?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; SPILL_IO_BUF_BYTES];
    let mut total = 0u64;
    loop {
        let n = file.read(&mut buf).map_err(|e| MediaSpillError::Io {
            reason: format!("read staging file for verification: {}", e.kind()),
        })?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        total = total.saturating_add(n as u64);
    }
    Ok((total, encode_hex_lower(&hasher.finalize())))
}

/// Zero-copy streaming media sink that spills payloads > 64 KiB to a pinned cache root.
#[derive(uniffi::Object)]
pub struct MediaSpillSink {
    inner: Mutex<SinkInner>,
    dispatcher: ProgressDispatcher,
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
        let (target_parent, target_name, display_target_path) =
            root.prepare_write_target(&config.relative_target_path)?;

        let min_interval_ms = config
            .progress_min_interval_ms
            .unwrap_or(DEFAULT_PROGRESS_MIN_INTERVAL_MS);
        let min_bytes = config
            .progress_min_bytes
            .unwrap_or(DEFAULT_PROGRESS_MIN_BYTES);

        let has_callback = progress.is_some();
        let throttler = ProgressThrottler::new(
            config.transfer_id.clone(),
            config.expected_total_bytes,
            has_callback,
            clock,
            min_interval_ms,
            min_bytes,
        );

        Ok(Arc::new(Self {
            inner: Mutex::new(SinkInner {
                transfer_id: config.transfer_id,
                root,
                target_parent,
                target_name,
                display_target_path,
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
            dispatcher: ProgressDispatcher::new(progress),
            callback_faults: AtomicU64::new(0),
        }))
    }

    #[cfg(test)]
    pub(super) fn staged_path_for_test(&self) -> Option<PathBuf> {
        let guard = self.inner.lock().ok()?;
        match &guard.storage {
            Storage::Spilled { temp_name, .. } => Some(guard.root.staging_path_for_test(temp_name)),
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

    /// Appends a bounded chunk of bytes, spilling to private disk staging past the threshold.
    pub fn write_chunk(&self, chunk: Vec<u8>) -> Result<u64, MediaSpillError> {
        let outcome = std::panic::catch_unwind(AssertUnwindSafe(|| {
            let written = {
                let mut guard = self.inner.lock().map_err(|_| MediaSpillError::Poisoned)?;
                let update = guard.write_chunk(&chunk)?;
                if let Some(u) = update {
                    self.dispatcher.enqueue(u);
                }
                guard.bytes_written
            };
            self.dispatcher.drain(&self.callback_faults);
            Ok(written)
        }));
        match outcome {
            Ok(res) => res,
            Err(_) => Err(MediaSpillError::Internal),
        }
    }

    /// Authenticates persisted bytes & SHA-256 digest and atomically publishes spilled payloads.
    pub fn finalize(&self) -> Result<MediaSpillReceipt, MediaSpillError> {
        let outcome = std::panic::catch_unwind(AssertUnwindSafe(|| {
            let receipt = {
                let mut guard = self.inner.lock().map_err(|_| MediaSpillError::Poisoned)?;
                let (receipt, update) = guard.finalize()?;
                if let Some(u) = update {
                    self.dispatcher.enqueue(u);
                }
                receipt
            };
            self.dispatcher.drain(&self.callback_faults);
            Ok(receipt)
        }));
        match outcome {
            Ok(res) => res,
            Err(_) => Err(MediaSpillError::Internal),
        }
    }

    /// Cancels the transfer and unlinks any staged spill file immediately. Idempotent.
    pub fn cancel(&self) -> bool {
        std::panic::catch_unwind(AssertUnwindSafe(|| {
            let canceled = {
                let Ok(mut guard) = self.inner.lock() else {
                    return false;
                };
                let (canceled, update) = guard.cancel();
                if let Some(u) = update {
                    self.dispatcher.enqueue(u);
                }
                canceled
            };
            self.dispatcher.drain(&self.callback_faults);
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
