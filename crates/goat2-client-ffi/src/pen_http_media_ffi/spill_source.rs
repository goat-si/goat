//! OPT-15 zero-copy chunked media spill reader (`MediaSpillSource`).
//!
//! Streams bytes directly from a regular file pinned inside the cache root via descriptor-relative
//! `O_NOFOLLOW` opens in bounded chunks (default 64 KiB, max 4 MiB). Detects file truncation or
//! growth (`SizeMismatch`), verifies optional SHA-256 digest on EOF, and dispatches throttled
//! progress updates in strict FIFO order outside the state mutex.

use std::fs::File;
use std::io::Read;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use sha2::{Digest, Sha256};

#[path = "spill_common.rs"]
pub(super) mod spill_common;
use spill_common::{
    build_progress_throttler, cancel_with_progress, catch_unwind_lock_or, catch_unwind_result,
    ensure_active, run_locked_with_progress,
};

use super::spill_path::{PinnedCacheRoot, encode_hex_lower, normalize_expected_sha256};
use super::spill_progress::{
    DEFAULT_PROGRESS_MIN_BYTES, DEFAULT_PROGRESS_MIN_INTERVAL_MS, MediaProgressCallback,
    MonotonicProgressClock, ProgressClock, ProgressDispatcher, ProgressThrottler, QueuedProgress,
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
    /// Populated on EOF (`eof == true`) after size and SHA-256 verification succeed.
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
    fn fail(&mut self, err: MediaSpillError) -> MediaSpillError {
        self.file.take();
        self.state = MediaSpillState::Failed;
        err
    }

    fn read_next_chunk(
        &mut self,
        requested_max: u32,
    ) -> Result<(MediaSpillReadChunk, Option<QueuedProgress>), MediaSpillError> {
        ensure_active(self.state)?;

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
                return Err(self.fail(MediaSpillError::Io {
                    reason: format!("read spill source: {}", e.kind()),
                }));
            }
        };

        if n == 0 {
            let final_len = file
                .metadata()
                .map(|m| m.len())
                .map_err(|e| MediaSpillError::Io {
                    reason: format!("stat spill source at EOF: {}", e.kind()),
                });
            self.file.take();
            let final_len = match final_len {
                Ok(len) => len,
                Err(err) => return Err(self.fail(err)),
            };
            if self.bytes_read != self.total_bytes || final_len != self.total_bytes {
                return Err(self.fail(MediaSpillError::SizeMismatch {
                    expected: self.total_bytes,
                    actual: if self.bytes_read != self.total_bytes {
                        self.bytes_read
                    } else {
                        final_len
                    },
                }));
            }
            let digest = encode_hex_lower(&self.hasher.clone().finalize());
            if let Some(expected) = self.expected_sha256_hex.clone()
                && digest != expected
            {
                return Err(self.fail(MediaSpillError::DigestMismatch {
                    expected,
                    actual: digest,
                }));
            }
            self.state = MediaSpillState::Finalized;
            let update = self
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
                update,
            ));
        }

        let next_read = self.bytes_read.saturating_add(n as u64);
        if next_read > self.total_bytes {
            return Err(self.fail(MediaSpillError::SizeMismatch {
                expected: self.total_bytes,
                actual: next_read,
            }));
        }

        buf.truncate(n);
        let offset = self.bytes_read;
        self.hasher.update(&buf);
        self.bytes_read = next_read;
        let update = self.progress.maybe_emit(self.bytes_read, true);
        Ok((
            MediaSpillReadChunk {
                data: buf,
                offset,
                total_bytes: self.total_bytes,
                eof: false,
                sha256_hex: None,
            },
            update,
        ))
    }

    fn cancel(&mut self) -> (bool, Option<QueuedProgress>) {
        if self.state != MediaSpillState::Active {
            return (false, None);
        }
        self.file.take();
        self.state = MediaSpillState::Canceled;
        let update = self
            .progress
            .emit_terminal(self.bytes_read, true, false, true);
        (true, update)
    }
}

/// Bounded zero-copy streaming reader for files confined inside a pinned cache root.
#[derive(uniffi::Object)]
pub struct MediaSpillSource {
    inner: Mutex<SourceInner>,
    dispatcher: ProgressDispatcher,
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
        let (file, total_bytes) = root.open_read_file(&config.relative_source_path)?;

        let throttler = build_progress_throttler(
            config.transfer_id,
            Some(total_bytes),
            progress.is_some(),
            clock,
            config.progress_min_interval_ms,
            config.progress_min_bytes,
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
            dispatcher: ProgressDispatcher::new(progress),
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
        catch_unwind_result(|| {
            Self::open_with_clock(config, progress, MonotonicProgressClock::new())
        })
    }

    /// Cancels reading and closes the underlying file descriptor immediately. Idempotent.
    pub fn cancel(&self) -> bool {
        cancel_with_progress(
            &self.inner,
            &self.dispatcher,
            &self.callback_faults,
            SourceInner::cancel,
        )
    }

    pub fn total_bytes(&self) -> u64 {
        catch_unwind_lock_or(&self.inner, 0, |g| g.total_bytes)
    }

    pub fn bytes_read(&self) -> u64 {
        catch_unwind_lock_or(&self.inner, 0, |g| g.bytes_read)
    }

    pub fn state(&self) -> MediaSpillState {
        catch_unwind_lock_or(&self.inner, MediaSpillState::Failed, |g| g.state)
    }
}

/// Not called by an app today, so not exported.
impl MediaSpillSource {
    /// Reads the next bounded chunk (`0` uses the 64 KiB default; capped at 4 MiB).
    pub fn read_next_chunk(&self, max_bytes: u32) -> Result<MediaSpillReadChunk, MediaSpillError> {
        run_locked_with_progress(
            &self.inner,
            &self.dispatcher,
            &self.callback_faults,
            |guard| guard.read_next_chunk(max_bytes),
        )
    }

    pub fn callback_faults(&self) -> u64 {
        self.callback_faults.load(Ordering::Relaxed)
    }
}
