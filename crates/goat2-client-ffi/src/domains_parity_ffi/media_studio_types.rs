//! UniFFI value records, enums, and conversions for the `media_studio` parity facade.

use goat2_client_core::domains::media_studio::{
    MediaAsset, MediaAssetKind, MediaAssetSource, MediaDeletePlan, MediaExportState,
    MediaGalleryFilter, MediaGenerationJob, MediaJobStatus, MediaPreviewCacheEntry,
    MediaPreviewCacheStats, MediaStudioChange, MediaStudioChangeBatch,
};

use super::wake::FfiParityRpcRequest;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum FfiMediaJobStatus {
    Queued,
    Running,
    Completed,
    Failed,
    Cancelled,
}

impl From<FfiMediaJobStatus> for MediaJobStatus {
    fn from(v: FfiMediaJobStatus) -> Self {
        match v {
            FfiMediaJobStatus::Queued => Self::Queued,
            FfiMediaJobStatus::Running => Self::Running,
            FfiMediaJobStatus::Completed => Self::Completed,
            FfiMediaJobStatus::Failed => Self::Failed,
            FfiMediaJobStatus::Cancelled => Self::Cancelled,
        }
    }
}

impl From<MediaJobStatus> for FfiMediaJobStatus {
    fn from(v: MediaJobStatus) -> Self {
        match v {
            MediaJobStatus::Queued => Self::Queued,
            MediaJobStatus::Running => Self::Running,
            MediaJobStatus::Completed => Self::Completed,
            MediaJobStatus::Failed => Self::Failed,
            MediaJobStatus::Cancelled => Self::Cancelled,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum FfiMediaAssetKind {
    Image,
    Video,
    Audio,
}

impl From<FfiMediaAssetKind> for MediaAssetKind {
    fn from(v: FfiMediaAssetKind) -> Self {
        match v {
            FfiMediaAssetKind::Image => Self::Image,
            FfiMediaAssetKind::Video => Self::Video,
            FfiMediaAssetKind::Audio => Self::Audio,
        }
    }
}

impl From<MediaAssetKind> for FfiMediaAssetKind {
    fn from(v: MediaAssetKind) -> Self {
        match v {
            MediaAssetKind::Image => Self::Image,
            MediaAssetKind::Video => Self::Video,
            MediaAssetKind::Audio => Self::Audio,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum FfiMediaAssetSource {
    Generated,
    Uploaded,
}

impl From<FfiMediaAssetSource> for MediaAssetSource {
    fn from(v: FfiMediaAssetSource) -> Self {
        match v {
            FfiMediaAssetSource::Generated => Self::Generated,
            FfiMediaAssetSource::Uploaded => Self::Uploaded,
        }
    }
}

impl From<MediaAssetSource> for FfiMediaAssetSource {
    fn from(v: MediaAssetSource) -> Self {
        match v {
            MediaAssetSource::Generated => Self::Generated,
            MediaAssetSource::Uploaded => Self::Uploaded,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum FfiMediaExportState {
    Idle,
    Exporting { destination: String },
    Exported { destination: String },
    Failed { reason: String },
}

impl From<FfiMediaExportState> for MediaExportState {
    fn from(v: FfiMediaExportState) -> Self {
        match v {
            FfiMediaExportState::Idle => Self::Idle,
            FfiMediaExportState::Exporting { destination } => Self::Exporting { destination },
            FfiMediaExportState::Exported { destination } => Self::Exported { destination },
            FfiMediaExportState::Failed { reason } => Self::Failed { reason },
        }
    }
}

impl From<MediaExportState> for FfiMediaExportState {
    fn from(v: MediaExportState) -> Self {
        match v {
            MediaExportState::Idle => Self::Idle,
            MediaExportState::Exporting { destination } => Self::Exporting { destination },
            MediaExportState::Exported { destination } => Self::Exported { destination },
            MediaExportState::Failed { reason } => Self::Failed { reason },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiMediaAsset {
    pub asset_id: String,
    pub environment_id: String,
    pub kind: FfiMediaAssetKind,
    pub source: FfiMediaAssetSource,
    pub model_id: Option<String>,
    pub aspect_ratio: String,
    pub mime_type: String,
    pub width: u32,
    pub height: u32,
    pub byte_size: u64,
    pub prompt: Option<String>,
    pub created_at_ms: u64,
    pub job_id: Option<String>,
    pub export_state: FfiMediaExportState,
}

impl From<FfiMediaAsset> for MediaAsset {
    fn from(v: FfiMediaAsset) -> Self {
        Self {
            asset_id: v.asset_id,
            environment_id: v.environment_id,
            kind: v.kind.into(),
            source: v.source.into(),
            model_id: v.model_id,
            aspect_ratio: v.aspect_ratio,
            mime_type: v.mime_type,
            width: v.width,
            height: v.height,
            byte_size: v.byte_size,
            prompt: v.prompt,
            created_at_ms: v.created_at_ms,
            job_id: v.job_id,
            export_state: v.export_state.into(),
        }
    }
}

impl From<MediaAsset> for FfiMediaAsset {
    fn from(v: MediaAsset) -> Self {
        Self {
            asset_id: v.asset_id,
            environment_id: v.environment_id,
            kind: v.kind.into(),
            source: v.source.into(),
            model_id: v.model_id,
            aspect_ratio: v.aspect_ratio,
            mime_type: v.mime_type,
            width: v.width,
            height: v.height,
            byte_size: v.byte_size,
            prompt: v.prompt,
            created_at_ms: v.created_at_ms,
            job_id: v.job_id,
            export_state: v.export_state.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiMediaGenerationJob {
    pub job_id: String,
    pub environment_id: String,
    pub provider: String,
    pub model_id: String,
    pub kind: FfiMediaAssetKind,
    pub aspect_ratio: String,
    pub prompt: String,
    pub status: FfiMediaJobStatus,
    pub progress_percent: u8,
    pub error_message: Option<String>,
    pub output_asset_id: Option<String>,
    pub created_at_ms: u64,
    pub updated_at_ms: u64,
}

impl From<MediaGenerationJob> for FfiMediaGenerationJob {
    fn from(v: MediaGenerationJob) -> Self {
        Self {
            job_id: v.job_id,
            environment_id: v.environment_id,
            provider: v.provider,
            model_id: v.model_id,
            kind: v.kind.into(),
            aspect_ratio: v.aspect_ratio,
            prompt: v.prompt,
            status: v.status.into(),
            progress_percent: v.progress_percent,
            error_message: v.error_message,
            output_asset_id: v.output_asset_id,
            created_at_ms: v.created_at_ms,
            updated_at_ms: v.updated_at_ms,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiEnqueuedMediaJob {
    pub job: FfiMediaGenerationJob,
    pub request: FfiParityRpcRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiMediaPreviewCacheEntry {
    pub asset_id: String,
    pub local_path: String,
    pub byte_size: u64,
    pub mime_type: String,
    pub last_accessed_ms: u64,
    pub pinned: bool,
}

impl From<FfiMediaPreviewCacheEntry> for MediaPreviewCacheEntry {
    fn from(v: FfiMediaPreviewCacheEntry) -> Self {
        Self {
            asset_id: v.asset_id,
            local_path: v.local_path,
            byte_size: v.byte_size,
            mime_type: v.mime_type,
            last_accessed_ms: v.last_accessed_ms,
            pinned: v.pinned,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct FfiMediaPreviewCacheStats {
    pub entry_count: u64,
    pub total_bytes: u64,
    pub max_bytes: u64,
    pub max_entries: u64,
}

impl From<MediaPreviewCacheStats> for FfiMediaPreviewCacheStats {
    fn from(v: MediaPreviewCacheStats) -> Self {
        Self {
            entry_count: v.entry_count,
            total_bytes: v.total_bytes,
            max_bytes: v.max_bytes,
            max_entries: v.max_entries,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiMediaGalleryFilter {
    pub kind: Option<FfiMediaAssetKind>,
    pub source: Option<FfiMediaAssetSource>,
    pub query: String,
}

impl From<FfiMediaGalleryFilter> for MediaGalleryFilter {
    fn from(v: FfiMediaGalleryFilter) -> Self {
        Self {
            kind: v.kind.map(Into::into),
            source: v.source.map(Into::into),
            query: v.query,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiMediaDeletePlan {
    pub asset_id: String,
    pub request: FfiParityRpcRequest,
    pub evicted_local_path: Option<String>,
}

impl From<MediaDeletePlan> for FfiMediaDeletePlan {
    fn from(v: MediaDeletePlan) -> Self {
        Self {
            asset_id: v.asset_id,
            request: v.request.into(),
            evicted_local_path: v.evicted_local_path,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum FfiMediaStudioChange {
    AssetUpserted {
        asset_id: String,
        source: FfiMediaAssetSource,
    },
    AssetDeleted {
        asset_id: String,
    },
    JobUpdated {
        job_id: String,
        status: FfiMediaJobStatus,
        progress_percent: u8,
    },
    PreviewCacheUpdated {
        entry_count: u64,
        total_bytes: u64,
        evicted_count: u64,
    },
    ExportUpdated {
        asset_id: String,
        state: FfiMediaExportState,
    },
    FilterUpdated {
        matched_count: u64,
    },
}

impl From<MediaStudioChange> for FfiMediaStudioChange {
    fn from(v: MediaStudioChange) -> Self {
        match v {
            MediaStudioChange::AssetUpserted { asset_id, source } => Self::AssetUpserted {
                asset_id,
                source: source.into(),
            },
            MediaStudioChange::AssetDeleted { asset_id } => Self::AssetDeleted { asset_id },
            MediaStudioChange::JobUpdated {
                job_id,
                status,
                progress_percent,
            } => Self::JobUpdated {
                job_id,
                status: status.into(),
                progress_percent,
            },
            MediaStudioChange::PreviewCacheUpdated {
                entry_count,
                total_bytes,
                evicted_count,
            } => Self::PreviewCacheUpdated {
                entry_count,
                total_bytes,
                evicted_count,
            },
            MediaStudioChange::ExportUpdated { asset_id, state } => Self::ExportUpdated {
                asset_id,
                state: state.into(),
            },
            MediaStudioChange::FilterUpdated { matched_count } => {
                Self::FilterUpdated { matched_count }
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiMediaStudioChangeBatch {
    pub from_revision: u64,
    pub revision: u64,
    pub changes: Vec<FfiMediaStudioChange>,
    pub has_more: bool,
}

impl From<MediaStudioChangeBatch> for FfiMediaStudioChangeBatch {
    fn from(v: MediaStudioChangeBatch) -> Self {
        Self {
            from_revision: v.from_revision,
            revision: v.revision,
            changes: v.changes.into_iter().map(Into::into).collect(),
            has_more: v.has_more,
        }
    }
}
