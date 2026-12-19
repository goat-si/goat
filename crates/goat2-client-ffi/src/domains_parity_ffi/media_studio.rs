//! Thin UniFFI handle for `goat2_client_core::domains::media_studio::MediaStudioStore`.

use std::sync::Arc;

use goat2_client_core::domains::media_studio::MediaStudioStore;

pub use super::media_studio_types::{
    FfiEnqueuedMediaJob, FfiMediaAsset, FfiMediaAssetKind, FfiMediaAssetSource, FfiMediaDeletePlan,
    FfiMediaExportState, FfiMediaGalleryFilter, FfiMediaGenerationJob, FfiMediaJobStatus,
    FfiMediaPreviewCacheEntry, FfiMediaPreviewCacheStats, FfiMediaStudioChange,
    FfiMediaStudioChangeBatch,
};
use super::wake::{FfiParityDomain, FfiParityStoreError, ParityChangeListener, ParityStoreCell};
use crate::rpc_ffi::FfiRpcRequestSpec;

/// Thread-safe UniFFI facade over [`MediaStudioStore`] with lock-safe wake signaling.
#[derive(uniffi::Object)]
pub struct MediaStudioStoreHandle {
    cell: ParityStoreCell<MediaStudioStore>,
}

fn meta(store: &MediaStudioStore) -> (u64, u64) {
    (store.revision(), store.pending_changes())
}

#[uniffi::export]
impl MediaStudioStoreHandle {
    #[uniffi::constructor]
    pub fn new(environment_id: String) -> Arc<Self> {
        Arc::new(Self {
            cell: ParityStoreCell::new(
                FfiParityDomain::MediaStudio,
                MediaStudioStore::new(environment_id),
            ),
        })
    }

    #[uniffi::constructor]
    pub fn with_cache_limits(
        environment_id: String,
        max_cache_bytes: u64,
        max_cache_entries: u32,
    ) -> Arc<Self> {
        Arc::new(Self {
            cell: ParityStoreCell::new(
                FfiParityDomain::MediaStudio,
                MediaStudioStore::with_cache_limits(
                    environment_id,
                    max_cache_bytes,
                    max_cache_entries as usize,
                ),
            ),
        })
    }

    pub fn upsert_asset(&self, asset: FfiMediaAsset) -> Result<(), FfiParityStoreError> {
        self.cell
            .mutate(|store| store.upsert_asset(asset.into()), meta)?
            .map_err(Into::into)
    }

    pub fn set_filter(&self, filter: FfiMediaGalleryFilter) -> Result<(), FfiParityStoreError> {
        self.cell
            .mutate(|store| store.set_filter(filter.into()), meta)
    }

    pub fn filtered_assets(&self) -> Result<Vec<FfiMediaAsset>, FfiParityStoreError> {
        self.cell.read(|store| {
            store
                .filtered_assets()
                .into_iter()
                .map(Into::into)
                .collect()
        })
    }

    pub fn enqueue_generation_job(
        &self,
        provider: String,
        model_id: String,
        kind: FfiMediaAssetKind,
        aspect_ratio: String,
        prompt: String,
        now_ms: u64,
    ) -> Result<FfiEnqueuedMediaJob, FfiParityStoreError> {
        self.cell
            .mutate(
                |store| {
                    store.enqueue_generation_job(
                        &provider,
                        &model_id,
                        kind.into(),
                        &aspect_ratio,
                        &prompt,
                        now_ms,
                    )
                },
                meta,
            )?
            .map(|(job, request)| FfiEnqueuedMediaJob {
                job: job.into(),
                request: request.into(),
            })
            .map_err(Into::into)
    }

    pub fn update_job_progress(
        &self,
        job_id: String,
        next_status: FfiMediaJobStatus,
        progress_percent: u8,
        output_asset_id: Option<String>,
        error_message: Option<String>,
        now_ms: u64,
    ) -> Result<FfiMediaGenerationJob, FfiParityStoreError> {
        self.cell
            .mutate(
                |store| {
                    store.update_job_progress(
                        &job_id,
                        next_status.into(),
                        progress_percent,
                        output_asset_id,
                        error_message,
                        now_ms,
                    )
                },
                meta,
            )?
            .map(Into::into)
            .map_err(Into::into)
    }

    pub fn active_jobs(&self) -> Result<Vec<FfiMediaGenerationJob>, FfiParityStoreError> {
        self.cell
            .read(|store| store.active_jobs().into_iter().map(Into::into).collect())
    }

    pub fn put_preview_cache(
        &self,
        entry: FfiMediaPreviewCacheEntry,
    ) -> Result<Vec<String>, FfiParityStoreError> {
        self.cell
            .mutate(|store| store.put_preview_cache(entry.into()), meta)?
            .map_err(Into::into)
    }

    pub fn touch_preview_cache(
        &self,
        asset_id: String,
        now_ms: u64,
    ) -> Result<bool, FfiParityStoreError> {
        self.cell
            .mutate(|store| store.touch_preview_cache(&asset_id, now_ms), meta)
    }

    pub fn preview_cache_stats(&self) -> Result<FfiMediaPreviewCacheStats, FfiParityStoreError> {
        self.cell.read(|store| store.preview_cache_stats().into())
    }

    pub fn build_export_request(
        &self,
        asset_id: String,
        destination: String,
    ) -> Result<FfiRpcRequestSpec, FfiParityStoreError> {
        self.cell
            .mutate(
                |store| store.build_export_request(&asset_id, &destination),
                meta,
            )?
            .map(Into::into)
            .map_err(Into::into)
    }

    pub fn complete_export(
        &self,
        asset_id: String,
        exported_destination: Option<String>,
        error_reason: Option<String>,
    ) -> Result<(), FfiParityStoreError> {
        let outcome = match (exported_destination, error_reason) {
            (Some(dest), None) => Ok(dest),
            (_, Some(err)) => Err(err),
            (None, None) => Err("export failed".to_owned()),
        };
        self.cell
            .mutate(|store| store.complete_export(&asset_id, outcome), meta)?
            .map_err(Into::into)
    }

    pub fn build_delete_asset_plan(
        &self,
        asset_id: String,
    ) -> Result<FfiMediaDeletePlan, FfiParityStoreError> {
        self.cell
            .mutate(|store| store.build_delete_asset_plan(&asset_id), meta)?
            .map(Into::into)
            .map_err(Into::into)
    }

    pub fn subscribe(
        &self,
        listener: Arc<dyn ParityChangeListener>,
    ) -> Result<u64, FfiParityStoreError> {
        self.cell.subscribe(listener, meta)
    }

    pub fn unsubscribe(&self, id: u64) -> Result<bool, FfiParityStoreError> {
        self.cell.unsubscribe(id, meta)
    }

    pub fn drain_changes(
        &self,
        byte_budget: u64,
    ) -> Result<FfiMediaStudioChangeBatch, FfiParityStoreError> {
        self.cell.drain(byte_budget, |store, budget| {
            store.drain_changes(budget).into()
        })
    }

    pub fn listener_failures(&self) -> u64 {
        self.cell.listener_failures()
    }
}
