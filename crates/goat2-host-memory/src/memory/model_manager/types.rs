use std::path::PathBuf;

use goat2_contracts::MemorySemanticStatus;

/// Default pinned Hugging Face commit revision for `hotchpotch/bekko-embedding-v1-a8m`
/// under `<data_dir>/models/bekko-embedding-v1-a8m/`.
pub const BEKKO_DEFAULT_REVISION: &str = "c721113d59a1d91b447450324f51c4b3332c924a";

/// Reject the empty input digest to catch placeholder manifests.
pub(super) const EMPTY_INPUT_SHA256: &str =
    "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

pub(super) const BEKKO_NOTICE_TEXT: &str = "\
Model: hotchpotch/bekko-embedding-v1-a8m\n\
Revision: c721113d59a1d91b447450324f51c4b3332c924a\n\
License: MIT\n\
Source: https://huggingface.co/hotchpotch/bekko-embedding-v1-a8m\n";

/// Estimated resident set size (~89 MiB) when `bekko-embedding-v1-a8m` ONNX int8 is loaded.
pub const BEKKO_ESTIMATED_RAM_BYTES: u64 = 89 * 1024 * 1024;

pub const BEKKO_LICENSE: &str = "MIT";

pub(super) const BEKKO_MODELS_SUBDIR: &str = "bekko-embedding-v1-a8m";

pub(super) const STREAM_BUFFER_BYTES: usize = 16 * 1024;

pub(super) const DUPLEX_BRIDGE_CAPACITY_BYTES: usize = 64 * 1024;

/// Errors returned while validating, downloading, resuming, or verifying Bekko model artifacts.
#[derive(Debug, thiserror::Error)]
pub enum BekkoDownloadError {
    #[error("invalid bekko model manifest: {0}")]
    InvalidManifest(String),
    #[error("proxy error while downloading bekko model: {0}")]
    ProxyError(String),
    #[error("network offline or unreachable while downloading bekko model: {0}")]
    OfflineOrNetwork(String),
    #[error("unexpected HTTP status {status} while downloading `{url}`")]
    HttpStatus { status: u16, url: String },
    #[error("bekko model download deferred on metered network")]
    MeteredNetworkDeferred,
    #[error(
        "bekko artifact `{filename}` size mismatch: expected {expected} bytes, got {actual} bytes"
    )]
    SizeMismatch {
        filename: String,
        expected: u64,
        actual: u64,
    },
    #[error("bekko artifact `{filename}` SHA-256 mismatch: expected {expected}, got {actual}")]
    ChecksumMismatch {
        filename: String,
        expected: String,
        actual: String,
    },
    #[error("bekko model download was cancelled")]
    Cancelled,
    #[error("bekko model storage I/O error: {0}")]
    Io(#[from] std::io::Error),
}

/// Detailed install outcome returned by [`super::BekkoModelManager::ensure_downloaded`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BekkoInstallOutcome {
    /// Every artifact in the manifest was already on disk with verified size and SHA-256.
    AlreadyInstalled {
        model_dir: PathBuf,
        status: MemorySemanticStatus,
    },
    /// One or more artifacts were downloaded (or resumed), verified, and atomically promoted.
    Downloaded {
        model_dir: PathBuf,
        resumed_from_bytes: u64,
        status: MemorySemanticStatus,
    },
}

impl BekkoInstallOutcome {
    pub fn status(&self) -> &MemorySemanticStatus {
        match self {
            Self::AlreadyInstalled { status, .. } | Self::Downloaded { status, .. } => status,
        }
    }
}

/// The model every vector of this manager comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmbeddingModel {
    pub id: String,
    pub sha256: String,
    pub dimension: usize,
    pub provider: String,
}
