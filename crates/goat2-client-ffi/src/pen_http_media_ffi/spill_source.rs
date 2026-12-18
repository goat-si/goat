//! OPT-15 zero-copy chunked media spill reader (`MediaSpillSource`).
//!
//! Streams bytes directly from a regular file pinned inside the cache root in bounded chunks
//! (default 64 KiB, max 4 MiB) without loading large payloads into memory or encoding them as
//! base64 JSON. Computes an incremental SHA-256 digest and emits throttled progress updates.

use std::fs::File;
use std::io::Read;
use std::panic::AssertUnwindSafe;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use sha2::{Digest, Sha256};

use super::spill_path::{PinnedCacheRoot, encode_hex_lower, normalize_expected_sha256};
use super::spill_progress::{
    DEFAULT_PROGRESS_MIN_BYTES, DEFAULT_PROGRESS_MIN_INTERVAL_MS, MediaProgressCallback,
    MonotonicProgressClock, PendingProgress, ProgressClock, ProgressThrottler, deliver_progress,
};
use super::spill_types::{
    MEDIA_SPILL_MAX_CHUNK_BYTES, MediaSpillError, MediaSpillState, validate_transfer_id,
};

/// Default chunk size read per FFI call (64 KiB).
pub const DEFAULT_MEDIA_SPILL_READ_CHUNK_BYTES: u32 = 64 * 1024;

/// Configuration for [`MediaSpillSource`].
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct MediaSpillSourceConfig {
    pub transfer_id: String,
    pub cache_root: String,
    pub relative_source_path: String,
    pub expected_sha256_hex: Option<String>,
    pub progress_min_interval_ms: Option<u64>,
    pub progress_min_bytes: Option<u64>,
}

/// Default source configuration reading `relative_source_path` inside `cache_root`.
#[uniffi::export]
pub fn default_media_spill_source_config(
    transfer_id: String,
    cache_root: String,
    relative_source_path: String,
) -> MediaSpillSourceConfig {
    MediaSpillSourceConfig {
        transfer_id,
        cache_root,
        relative_source_path,
        expected_sha256_hex: None,
        progress_min_interval_ms: Some(DEFAULT_PROGRESS_MIN_INTERVAL_MS),
        progress_min_bytes: Some(DEFAULT_PROGRESS_MIN_BYTES),
    }
}

/// One bounded chunk read from [`MediaSpillSource`].
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct MediaSpillReadChunk {
    pub data: Vec<u8>,
    pub offset: u64,
    pub total_bytes: u64,
    pub eof: bool,
    /// Populated on EOF (`eof == true`) after SHA-256 verification succeeds.
    pub sha256_hex: Option<String>,
}

struct SourceInner {
    file: Option<File>,
    total_bytes: u64,
    bytes_read: u64,
    expected_sha256_hex: Option<String>,
    state: MediaSpillState,
    hasher: Sha256,
    progress: ProgressThrottler,
}

impl SourceInner {
    fn read_next_chunk(
        &mut self,
        requested_max: u32,
    ) -> Result<(MediaSpillReadChunk, Option<PendingProgress>), MediaSpillError> {
        match self.state {
            MediaSpillState::Active => {}
            MediaSpillState::Canceled => return Err(MediaSpillError::Canceled),
            MediaSpillState::Finalized | MediaSpillState::Failed => {
                return Err(MediaSpillError::AlreadyClosed);
            }
        }

        let max_bytes = if requested_max == 0 {
            DEFAULT_MEDIA_SPILL_READ_CHUNK_BYTES as usize
        } else {
            (requested_max as u64).min(MEDIA_SPILL_MAX_CHUNK_BYTES) as usize
        };

        let Some(file) = self.file.as_mut() else {
            return Err(MediaSpillError::AlreadyClosed);
        };

        let mut buf = vec![0u8; max_bytes];
        let n = match file.read(&mut buf) {
            Ok(n) => n,
            Err(e) => {
                self.file.take();
                self.state = MediaSpillState::Failed;
                return Err(MediaSpillError::Io {
                    reason: format!("read spill source: {}", e.kind()),
                });
            }
        };

        if n == 0 {
            self.file.take();
            let digest = encode_hex_lower(&self.hasher.clone().finalize());
            if let Some(expected) = &self.expected_sha256_hex
                && &digest != expected
            {
                let expected = expected.clone();
                self.state = MediaSpillState::Failed;
                return Err(MediaSpillError::DigestMismatch {
                    expected,
                    actual: digest,
                });
            }
            self.state = MediaSpillState::Finalized;
            let pending = self
                .progress
                .emit_terminal(self.bytes_read, true, true, false);
            return Ok((
                MediaSpillReadChunk {
                    data: Vec::new(),
                    offset: self.bytes_read,
                    total_bytes: self.total_bytes,
                    eof: true,
                    sha256_hex: Some(digest),
                },
                pending,
            ));
        }

        buf.truncate(n);
        let offset = self.bytes_read;
        self.hasher.update(&buf);
        self.bytes_read = self.bytes_read.saturating_add(n as u64);
        let pending = self.progress.maybe_emit(self.bytes_read, true);
        Ok((
            MediaSpillReadChunk {
                data: buf,
                offset,
                total_bytes: self.total_bytes,
                eof: false,
                sha256_hex: None,
            },
            pending,
        ))
    }

    fn cancel(&mut self) -> (bool, Option<PendingProgress>) {
        if self.state != MediaSpillState::Active {
            return (false, None);
        }
        self.file.take();
        self.state = MediaSpillState::Canceled;
        let pending = self
            .progress
            .emit_terminal(self.bytes_read, true, false, true);
        (true, pending)
    }
}

/// Bounded zero-copy streaming reader for files confined inside a pinned cache root.
#[derive(uniffi::Object)]
pub struct MediaSpillSource {
    inner: Mutex<SourceInner>,
    callback_faults: AtomicU64,
}

impl MediaSpillSource {
    pub(super) fn open_with_clock(
        config: MediaSpillSourceConfig,
        progress: Option<Arc<dyn MediaProgressCallback>>,
        clock: Arc<dyn ProgressClock>,
    ) -> Result<Arc<Self>, MediaSpillError> {
        validate_transfer_id(&config.transfer_id)?;
        let expected_sha256_hex = normalize_expected_sha256(config.expected_sha256_hex)?;
        let root = PinnedCacheRoot::pin(&config.cache_root)?;
        let (_canonical_path, file, total_bytes) =
            root.open_read_file(&config.relative_source_path)?;

        let min_interval_ms = config
            .progress_min_interval_ms
            .unwrap_or(DEFAULT_PROGRESS_MIN_INTERVAL_MS);
        let min_bytes = config
            .progress_min_bytes
            .unwrap_or(DEFAULT_PROGRESS_MIN_BYTES);

        let throttler = ProgressThrottler::new(
            config.transfer_id,
            Some(total_bytes),
            progress,
            clock,
            min_interval_ms,
            min_bytes,
        );

        Ok(Arc::new(Self {
            inner: Mutex::new(SourceInner {
                file: Some(file),
                total_bytes,
                bytes_read: 0,
                expected_sha256_hex,
                state: MediaSpillState::Active,
                hasher: Sha256::new(),
                progress: throttler,
            }),
            callback_faults: AtomicU64::new(0),
        }))
    }
}

#[uniffi::export]
impl MediaSpillSource {
    #[uniffi::constructor]
    pub fn open(
        config: MediaSpillSourceConfig,
        progress: Option<Arc<dyn MediaProgressCallback>>,
    ) -> Result<Arc<Self>, MediaSpillError> {
        match std::panic::catch_unwind(AssertUnwindSafe(|| {
            Self::open_with_clock(config, progress, MonotonicProgressClock::new())
        })) {
            Ok(res) => res,
            Err(_) => Err(MediaSpillError::Internal),
        }
    }

    /// Reads the next bounded chunk (`0` uses the 64 KiB default; capped at 4 MiB).
    pub fn read_next_chunk(&self, max_bytes: u32) -> Result<MediaSpillReadChunk, MediaSpillError> {
        let outcome = std::panic::catch_unwind(AssertUnwindSafe(|| {
            let (chunk, pending) = {
                let mut guard = self.inner.lock().map_err(|_| MediaSpillError::Poisoned)?;
                guard.read_next_chunk(max_bytes)?
            };
            deliver_progress(pending, &self.callback_faults);
            Ok(chunk)
        }));
        match outcome {
            Ok(res) => res,
            Err(_) => Err(MediaSpillError::Internal),
        }
    }

    /// Cancels reading and closes the underlying file descriptor immediately. Idempotent.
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

    pub fn total_bytes(&self) -> u64 {
        std::panic::catch_unwind(AssertUnwindSafe(|| {
            self.inner.lock().map(|g| g.total_bytes).unwrap_or(0)
        }))
        .unwrap_or(0)
    }

    pub fn bytes_read(&self) -> u64 {
        std::panic::catch_unwind(AssertUnwindSafe(|| {
            self.inner.lock().map(|g| g.bytes_read).unwrap_or(0)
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
