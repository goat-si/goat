//! Shared OPT-15 media spill constants, errors, lifecycle state, and UniFFI records.

use super::spill_progress::{DEFAULT_PROGRESS_MIN_BYTES, DEFAULT_PROGRESS_MIN_INTERVAL_MS};

/// Default OPT-15 threshold above which incoming media spills to disk (64 KiB).
pub const MEDIA_SPILL_THRESHOLD_BYTES: u64 = 64 * 1024;
/// Upper bound for configurable in-memory spill threshold (1 MiB) so RAM stays bounded.
pub const MAX_MEDIA_SPILL_THRESHOLD_BYTES: u64 = 1024 * 1024;
/// Default maximum payload size accepted by a spill sink (128 MiB).
pub const DEFAULT_MEDIA_SPILL_MAX_BYTES: u64 = 128 * 1024 * 1024;
/// Hard ceiling on spill payload size (256 MiB).
pub const HARD_MEDIA_SPILL_MAX_BYTES: u64 = 256 * 1024 * 1024;
/// Maximum single FFI chunk accepted by `write_chunk` or returned by `read_next_chunk` (4 MiB).
pub const MEDIA_SPILL_MAX_CHUNK_BYTES: u64 = 4 * 1024 * 1024;

const MAX_TRANSFER_ID_LEN: usize = 128;

/// Errors returned by OPT-15 media spill sinks and sources. Never panics across FFI.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum MediaSpillError {
    #[error("invalid media spill config: {reason}")]
    InvalidConfig { reason: String },
    #[error("invalid media spill path: {reason}")]
    InvalidPath { reason: String },
    #[error("media spill path escapes pinned cache root: {reason}")]
    PathEscape { reason: String },
    #[error("media spill source not found: {reason}")]
    NotFound { reason: String },
    #[error("media spill chunk of {bytes} bytes exceeds limit of {max}")]
    ChunkTooLarge { bytes: u64, max: u64 },
    #[error("media spill payload of {bytes} bytes exceeds limit of {max}")]
    PayloadTooLarge { bytes: u64, max: u64 },
    #[error("media spill size mismatch: expected {expected} bytes, got {actual}")]
    SizeMismatch { expected: u64, actual: u64 },
    #[error("media spill SHA-256 mismatch: expected {expected}, got {actual}")]
    DigestMismatch { expected: String, actual: String },
    #[error("media spill transfer was canceled")]
    Canceled,
    #[error("media spill transfer is already closed")]
    AlreadyClosed,
    #[error("media spill I/O error: {reason}")]
    Io { reason: String },
    #[error("media spill lock poisoned; recreate transfer")]
    Poisoned,
    #[error("internal media spill error")]
    Internal,
}

/// Lifecycle state of a [`super::MediaSpillSink`] or [`super::MediaSpillSource`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum MediaSpillState {
    Active,
    Finalized,
    Canceled,
    Failed,
}

/// Configuration for [`super::MediaSpillSink`].
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct MediaSpillSinkConfig {
    pub transfer_id: String,
    pub cache_root: String,
    pub relative_target_path: String,
    pub expected_total_bytes: Option<u64>,
    pub expected_sha256_hex: Option<String>,
    /// Defaults to `64 KiB` (`MEDIA_SPILL_THRESHOLD_BYTES`); capped at `1 MiB`.
    pub spill_threshold_bytes: Option<u64>,
    /// Defaults to `128 MiB`; capped at `256 MiB`.
    pub max_bytes: Option<u64>,
    /// When `true`, even payloads `<= spill_threshold_bytes` are atomically persisted to disk on
    /// `finalize()`. When `false`, small payloads return inline bytes without creating a file.
    pub always_persist_file: bool,
    pub progress_min_interval_ms: Option<u64>,
    pub progress_min_bytes: Option<u64>,
}

/// Default sink configuration targeting `relative_target_path` inside `cache_root`.
#[uniffi::export]
pub fn default_media_spill_sink_config(
    transfer_id: String,
    cache_root: String,
    relative_target_path: String,
) -> MediaSpillSinkConfig {
    MediaSpillSinkConfig {
        transfer_id,
        cache_root,
        relative_target_path,
        expected_total_bytes: None,
        expected_sha256_hex: None,
        spill_threshold_bytes: Some(MEDIA_SPILL_THRESHOLD_BYTES),
        max_bytes: Some(DEFAULT_MEDIA_SPILL_MAX_BYTES),
        always_persist_file: false,
        progress_min_interval_ms: Some(DEFAULT_PROGRESS_MIN_INTERVAL_MS),
        progress_min_bytes: Some(DEFAULT_PROGRESS_MIN_BYTES),
    }
}

/// Final verified receipt returned by [`super::MediaSpillSink::finalize`].
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct MediaSpillReceipt {
    pub transfer_id: String,
    pub bytes_written: u64,
    pub sha256_hex: String,
    pub spilled_to_disk: bool,
    pub spilled_path: Option<String>,
    pub inline_bytes: Option<Vec<u8>>,
}

/// Validated transfer id helper shared by sink and source.
pub(super) fn validate_transfer_id(id: &str) -> Result<(), MediaSpillError> {
    if id.is_empty() || id.len() > MAX_TRANSFER_ID_LEN || id.chars().any(char::is_control) {
        return Err(MediaSpillError::InvalidConfig {
            reason: "transfer_id must be 1..=128 printable characters".into(),
        });
    }
    Ok(())
}
