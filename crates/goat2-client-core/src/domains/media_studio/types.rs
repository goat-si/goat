//! Plain data records, errors, and change events for the `media_studio` domain store.

use crate::contracts::RpcRequestSpec;
use crate::domains::DomainError;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Lifecycle state of a media generation job.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaJobStatus {
    Queued,
    Running,
    Completed,
    Failed,
    Cancelled,
}

impl MediaJobStatus {
    pub const fn is_terminal(self) -> bool {
        matches!(self, Self::Completed | Self::Failed | Self::Cancelled)
    }
}

/// Typed error surface for `M1-H2` Media Studio domain operations.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum MediaStudioDomainError {
    #[error("media job `{job_id}` was not found")]
    JobNotFound { job_id: String },
    #[error("media asset `{asset_id}` was not found")]
    AssetNotFound { asset_id: String },
    #[error("invalid media job transition for `{job_id}`: {from:?} -> {to:?}")]
    InvalidTransition {
        job_id: String,
        from: MediaJobStatus,
        to: MediaJobStatus,
    },
    #[error("invalid progress percent {percent} (must be 0..=100 and non-decreasing)")]
    InvalidProgress { percent: u8 },
    #[error("invalid media prompt: {reason}")]
    InvalidPrompt { reason: String },
    #[error("invalid aspect ratio `{aspect}`")]
    InvalidAspectRatio { aspect: String },
    #[error("preview cache budget exceeded ({entry_bytes} > {max_bytes})")]
    CacheBudgetExceeded { entry_bytes: u64, max_bytes: u64 },
    #[error("invalid preview cache path `{path}`: {reason}")]
    InvalidCachePath { path: String, reason: String },
    #[error("invalid export destination: {reason}")]
    InvalidExportDestination { reason: String },
    #[error("media asset environment `{actual}` does not match store environment `{expected}`")]
    EnvironmentMismatch { expected: String, actual: String },
    #[error(transparent)]
    Domain(#[from] DomainError),
}

/// Kind of media artifact stored in the Media Studio gallery.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaAssetKind {
    Image,
    Video,
    Audio,
}

/// Origin of a gallery asset.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaAssetSource {
    Generated,
    Uploaded,
}

/// Export action progress state for an asset.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum MediaExportState {
    #[default]
    Idle,
    Exporting {
        destination: String,
    },
    Exported {
        destination: String,
    },
    Failed {
        reason: String,
    },
}

/// One generated or uploaded asset tracked in the Media Studio gallery.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaAsset {
    pub asset_id: String,
    pub environment_id: String,
    pub kind: MediaAssetKind,
    pub source: MediaAssetSource,
    pub model_id: Option<String>,
    pub aspect_ratio: String,
    pub mime_type: String,
    pub width: u32,
    pub height: u32,
    pub byte_size: u64,
    pub prompt: Option<String>,
    pub created_at_ms: u64,
    pub job_id: Option<String>,
    pub export_state: MediaExportState,
}

/// Active or historical media generation job with aspect/model metadata and progress tracking.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaGenerationJob {
    pub job_id: String,
    pub environment_id: String,
    pub provider: String,
    pub model_id: String,
    pub kind: MediaAssetKind,
    pub aspect_ratio: String,
    pub prompt: String,
    pub status: MediaJobStatus,
    pub progress_percent: u8,
    pub error_message: Option<String>,
    pub output_asset_id: Option<String>,
    pub created_at_ms: u64,
    pub updated_at_ms: u64,
}

/// Entry tracked in the bounded local preview cache manifest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaPreviewCacheEntry {
    pub asset_id: String,
    pub local_path: String,
    pub byte_size: u64,
    pub mime_type: String,
    pub last_accessed_ms: u64,
    pub pinned: bool,
}

/// Aggregate occupancy stats for the local preview cache manifest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaPreviewCacheStats {
    pub entry_count: u64,
    pub total_bytes: u64,
    pub max_bytes: u64,
    pub max_entries: u64,
}

/// Deterministic filter for browsing the Media Studio gallery.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaGalleryFilter {
    pub kind: Option<MediaAssetKind>,
    pub source: Option<MediaAssetSource>,
    pub query: String,
}

/// Combined RPC request and optional local preview file path to remove upon deleting an asset.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaDeletePlan {
    pub asset_id: String,
    pub request: RpcRequestSpec,
    pub evicted_local_path: Option<String>,
}

/// Revisioned change emitted by [`crate::domains::media_studio::MediaStudioStore`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MediaStudioChange {
    AssetUpserted {
        asset_id: String,
        source: MediaAssetSource,
    },
    AssetDeleted {
        asset_id: String,
    },
    JobUpdated {
        job_id: String,
        status: MediaJobStatus,
        progress_percent: u8,
    },
    PreviewCacheUpdated {
        entry_count: u64,
        total_bytes: u64,
        evicted_count: u64,
    },
    ExportUpdated {
        asset_id: String,
        state: MediaExportState,
    },
    FilterUpdated {
        matched_count: u64,
    },
}

impl MediaStudioChange {
    /// Approximate budget cost in bytes for bounded 64 KiB draining.
    pub fn byte_cost(&self) -> u64 {
        const BASE_OVERHEAD: u64 = 64;
        let payload = match self {
            Self::AssetUpserted { asset_id, .. } | Self::AssetDeleted { asset_id } => {
                asset_id.len() as u64
            }
            Self::JobUpdated { job_id, .. } => job_id.len() as u64,
            Self::PreviewCacheUpdated { .. } | Self::FilterUpdated { .. } => 24,
            Self::ExportUpdated { asset_id, state } => {
                let extra = match state {
                    MediaExportState::Idle => 0,
                    MediaExportState::Exporting { destination }
                    | MediaExportState::Exported { destination } => destination.len(),
                    MediaExportState::Failed { reason } => reason.len(),
                };
                (asset_id.len() + extra) as u64
            }
        };
        BASE_OVERHEAD.saturating_add(payload)
    }
}

/// Bounded batch of drained `media_studio` changes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaStudioChangeBatch {
    pub from_revision: u64,
    pub revision: u64,
    pub changes: Vec<MediaStudioChange>,
    pub has_more: bool,
}
