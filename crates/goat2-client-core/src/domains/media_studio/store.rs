//! Pure deterministic reducer for Media Studio gallery, jobs, bounded LRU cache, and actions.

use std::collections::{BTreeMap, VecDeque};

use serde_json::json;

use crate::contracts::{DEFAULT_DRAIN_BATCH_BYTES, RpcRequestSpec};
use crate::domains::media_studio::types::{
    MediaAsset, MediaAssetKind, MediaDeletePlan, MediaExportState, MediaGalleryFilter,
    MediaGenerationJob, MediaJobStatus, MediaPreviewCacheEntry, MediaPreviewCacheStats,
    MediaStudioChange, MediaStudioChangeBatch, MediaStudioDomainError,
};
use crate::domains::media_studio::validation::{
    is_valid_job_transition, validate_aspect_ratio, validate_cache_path, validate_prompt,
};

/// Default bounded local preview cache byte budget (`64 MiB`).
pub const DEFAULT_PREVIEW_CACHE_MAX_BYTES: u64 = 64 * 1024 * 1024;
/// Default bounded local preview cache entry cap.
pub const DEFAULT_PREVIEW_CACHE_MAX_ENTRIES: usize = 128;
/// Maximum retained undrained change events.
const MAX_PENDING_CHANGES: usize = 2_048;

/// Deterministic store for Media Studio gallery, generation job progress, and preview cache manifest.
#[derive(Debug, Clone)]
pub struct MediaStudioStore {
    environment_id: String,
    assets: BTreeMap<String, MediaAsset>,
    jobs: BTreeMap<String, MediaGenerationJob>,
    preview_cache: BTreeMap<String, MediaPreviewCacheEntry>,
    preview_cache_bytes: u64,
    max_cache_bytes: u64,
    max_cache_entries: usize,
    filter: MediaGalleryFilter,
    next_job_seq: u64,
    changes: VecDeque<(u64, MediaStudioChange)>,
    revision: u64,
    delivered_revision: u64,
}

impl MediaStudioStore {
    pub fn new(environment_id: impl Into<String>) -> Self {
        Self::with_cache_limits(
            environment_id,
            DEFAULT_PREVIEW_CACHE_MAX_BYTES,
            DEFAULT_PREVIEW_CACHE_MAX_ENTRIES,
        )
    }

    pub fn with_cache_limits(
        environment_id: impl Into<String>,
        max_cache_bytes: u64,
        max_cache_entries: usize,
    ) -> Self {
        Self {
            environment_id: environment_id.into(),
            assets: BTreeMap::new(),
            jobs: BTreeMap::new(),
            preview_cache: BTreeMap::new(),
            preview_cache_bytes: 0,
            max_cache_bytes: max_cache_bytes.max(1),
            max_cache_entries: max_cache_entries.max(1),
            filter: MediaGalleryFilter::default(),
            next_job_seq: 0,
            changes: VecDeque::new(),
            revision: 0,
            delivered_revision: 0,
        }
    }

    pub fn environment_id(&self) -> &str {
        &self.environment_id
    }

    pub fn asset(&self, asset_id: &str) -> Option<&MediaAsset> {
        self.assets.get(asset_id)
    }

    pub fn job(&self, job_id: &str) -> Option<&MediaGenerationJob> {
        self.jobs.get(job_id)
    }

    pub fn preview_cache_entry(&self, asset_id: &str) -> Option<&MediaPreviewCacheEntry> {
        self.preview_cache.get(asset_id)
    }

    pub fn preview_cache_stats(&self) -> MediaPreviewCacheStats {
        MediaPreviewCacheStats {
            entry_count: self.preview_cache.len() as u64,
            total_bytes: self.preview_cache_bytes,
            max_bytes: self.max_cache_bytes,
            max_entries: self.max_cache_entries as u64,
        }
    }

    /// Upsert a generated or uploaded asset into the gallery, rejecting foreign environments.
    pub fn upsert_asset(&mut self, asset: MediaAsset) -> Result<(), MediaStudioDomainError> {
        if asset.environment_id != self.environment_id {
            return Err(MediaStudioDomainError::EnvironmentMismatch {
                expected: self.environment_id.clone(),
                actual: asset.environment_id,
            });
        }
        validate_aspect_ratio(&asset.aspect_ratio)?;
        let asset_id = asset.asset_id.clone();
        let source = asset.source;
        self.assets.insert(asset_id.clone(), asset);
        self.push_change(MediaStudioChange::AssetUpserted { asset_id, source });
        Ok(())
    }

    /// Set the active gallery filter and emit a change event.
    pub fn set_filter(&mut self, filter: MediaGalleryFilter) {
        self.filter = filter;
        let matched_count = self.filtered_assets().len() as u64;
        self.push_change(MediaStudioChange::FilterUpdated { matched_count });
    }

    /// Return gallery assets matching the active filter, ordered newest-first (`created_at_ms` desc, `asset_id` asc).
    pub fn filtered_assets(&self) -> Vec<MediaAsset> {
        let query = self.filter.query.trim().to_ascii_lowercase();
        let mut out: Vec<MediaAsset> = self
            .assets
            .values()
            .filter(|asset| {
                if let Some(kind) = self.filter.kind
                    && asset.kind != kind
                {
                    return false;
                }
                if let Some(source) = self.filter.source
                    && asset.source != source
                {
                    return false;
                }
                if query.is_empty() {
                    return true;
                }
                asset
                    .prompt
                    .as_deref()
                    .is_some_and(|p| p.to_ascii_lowercase().contains(&query))
                    || asset
                        .model_id
                        .as_deref()
                        .is_some_and(|m| m.to_ascii_lowercase().contains(&query))
                    || asset.asset_id.to_ascii_lowercase().contains(&query)
            })
            .cloned()
            .collect();
        out.sort_by(|a, b| {
            b.created_at_ms
                .cmp(&a.created_at_ms)
                .then_with(|| a.asset_id.cmp(&b.asset_id))
        });
        out
    }

    /// Create and track a new queued generation job alongside its host RPC request.
    pub fn enqueue_generation_job(
        &mut self,
        provider: &str,
        model_id: &str,
        kind: MediaAssetKind,
        aspect_ratio: &str,
        prompt: &str,
        now_ms: u64,
    ) -> Result<(MediaGenerationJob, RpcRequestSpec), MediaStudioDomainError> {
        validate_prompt(prompt)?;
        validate_aspect_ratio(aspect_ratio)?;
        let provider = provider.trim();
        let model_id = model_id.trim();
        if provider.is_empty() || model_id.is_empty() {
            return Err(MediaStudioDomainError::InvalidPrompt {
                reason: "provider and model_id must be non-empty".into(),
            });
        }
        self.next_job_seq = self.next_job_seq.saturating_add(1);
        let job_id = format!("mjob_{:06}", self.next_job_seq);
        let job = MediaGenerationJob {
            job_id: job_id.clone(),
            environment_id: self.environment_id.clone(),
            provider: provider.to_owned(),
            model_id: model_id.to_owned(),
            kind,
            aspect_ratio: aspect_ratio.to_owned(),
            prompt: prompt.trim().to_owned(),
            status: MediaJobStatus::Queued,
            progress_percent: 0,
            error_message: None,
            output_asset_id: None,
            created_at_ms: now_ms,
            updated_at_ms: now_ms,
        };
        let request = self.rpc(
            "media.generate",
            json!({
                "jobId": job.job_id,
                "provider": job.provider,
                "model": job.model_id,
                "kind": job.kind,
                "aspectRatio": job.aspect_ratio,
                "prompt": job.prompt,
            }),
        );
        self.jobs.insert(job_id.clone(), job.clone());
        self.push_change(MediaStudioChange::JobUpdated {
            job_id,
            status: MediaJobStatus::Queued,
            progress_percent: 0,
        });
        Ok((job, request))
    }

    /// Advance a job's lifecycle state and progress percentage, enforcing strict state transitions.
    pub fn update_job_progress(
        &mut self,
        job_id: &str,
        next_status: MediaJobStatus,
        progress_percent: u8,
        output_asset_id: Option<String>,
        error_message: Option<String>,
        now_ms: u64,
    ) -> Result<MediaGenerationJob, MediaStudioDomainError> {
        if progress_percent > 100 {
            return Err(MediaStudioDomainError::InvalidProgress {
                percent: progress_percent,
            });
        }
        let Some(job) = self.jobs.get_mut(job_id) else {
            return Err(MediaStudioDomainError::JobNotFound {
                job_id: job_id.to_owned(),
            });
        };
        if !is_valid_job_transition(job.status, next_status) {
            return Err(MediaStudioDomainError::InvalidTransition {
                job_id: job_id.to_owned(),
                from: job.status,
                to: next_status,
            });
        }
        if matches!(next_status, MediaJobStatus::Running) && progress_percent < job.progress_percent
        {
            return Err(MediaStudioDomainError::InvalidProgress {
                percent: progress_percent,
            });
        }
        job.status = next_status;
        job.progress_percent = match next_status {
            MediaJobStatus::Completed => 100,
            MediaJobStatus::Queued => 0,
            _ => progress_percent,
        };
        if output_asset_id.is_some() {
            job.output_asset_id = output_asset_id;
        }
        if error_message.is_some() {
            job.error_message = error_message;
        }
        job.updated_at_ms = now_ms;
        let updated = job.clone();
        self.push_change(MediaStudioChange::JobUpdated {
            job_id: updated.job_id.clone(),
            status: updated.status,
            progress_percent: updated.progress_percent,
        });
        Ok(updated)
    }

    /// List active (non-terminal) generation jobs ordered by creation time ascending.
    pub fn active_jobs(&self) -> Vec<MediaGenerationJob> {
        let mut out: Vec<MediaGenerationJob> = self
            .jobs
            .values()
            .filter(|job| !job.status.is_terminal())
            .cloned()
            .collect();
        out.sort_by(|a, b| {
            a.created_at_ms
                .cmp(&b.created_at_ms)
                .then_with(|| a.job_id.cmp(&b.job_id))
        });
        out
    }

    /// Insert or replace an entry in the bounded local preview cache manifest using atomic LRU eviction.
    /// Returns the list of evicted `local_path`s for the native shell to delete from disk.
    pub fn put_preview_cache(
        &mut self,
        entry: MediaPreviewCacheEntry,
    ) -> Result<Vec<String>, MediaStudioDomainError> {
        validate_cache_path(&entry.local_path)?;
        if entry.byte_size > self.max_cache_bytes {
            return Err(MediaStudioDomainError::CacheBudgetExceeded {
                entry_bytes: entry.byte_size,
                max_bytes: self.max_cache_bytes,
            });
        }

        // Compute existing occupancy excluding any prior copy of this same asset_id.
        let replaced_bytes = self
            .preview_cache
            .get(&entry.asset_id)
            .map_or(0, |old| old.byte_size);
        let replaced_present = self.preview_cache.contains_key(&entry.asset_id);
        let base_bytes = self.preview_cache_bytes.saturating_sub(replaced_bytes);
        let base_count = self
            .preview_cache
            .len()
            .saturating_sub(usize::from(replaced_present));

        // Plan evictions strictly before mutating state so pinned-budget failure leaves cache intact.
        let mut candidates: Vec<(&String, u64, u64)> = self
            .preview_cache
            .iter()
            .filter(|(id, item)| *id != &entry.asset_id && !item.pinned)
            .map(|(id, item)| (id, item.last_accessed_ms, item.byte_size))
            .collect();
        candidates.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(b.0)));

        let mut planned_bytes = base_bytes;
        let mut planned_count = base_count;
        let mut to_evict_ids = Vec::new();
        for (cand_id, _, cand_bytes) in candidates {
            if planned_bytes.saturating_add(entry.byte_size) <= self.max_cache_bytes
                && planned_count < self.max_cache_entries
            {
                break;
            }
            planned_bytes = planned_bytes.saturating_sub(cand_bytes);
            planned_count = planned_count.saturating_sub(1);
            to_evict_ids.push(cand_id.clone());
        }

        if planned_bytes.saturating_add(entry.byte_size) > self.max_cache_bytes
            || planned_count >= self.max_cache_entries
        {
            return Err(MediaStudioDomainError::CacheBudgetExceeded {
                entry_bytes: entry.byte_size,
                max_bytes: self.max_cache_bytes,
            });
        }

        // Apply planned evictions and insertion atomically; only mark a local path for deletion
        // when ZERO retained manifest entries (including pinned ones) still reference that path.
        let mut candidate_evicted_paths = Vec::with_capacity(to_evict_ids.len());
        for evict_id in to_evict_ids {
            if let Some(removed) = self.preview_cache.remove(&evict_id) {
                self.preview_cache_bytes =
                    self.preview_cache_bytes.saturating_sub(removed.byte_size);
                candidate_evicted_paths.push(removed.local_path);
            }
        }
        if let Some(old) = self
            .preview_cache
            .insert(entry.asset_id.clone(), entry.clone())
        {
            self.preview_cache_bytes = self.preview_cache_bytes.saturating_sub(old.byte_size);
            if old.local_path != entry.local_path {
                candidate_evicted_paths.push(old.local_path);
            }
        }
        self.preview_cache_bytes = self.preview_cache_bytes.saturating_add(entry.byte_size);
        let mut evicted_paths = Vec::new();
        for path in candidate_evicted_paths {
            let still_referenced = self
                .preview_cache
                .values()
                .any(|retained| retained.local_path == path);
            if !still_referenced && !evicted_paths.contains(&path) {
                evicted_paths.push(path);
            }
        }
        self.push_change(MediaStudioChange::PreviewCacheUpdated {
            entry_count: self.preview_cache.len() as u64,
            total_bytes: self.preview_cache_bytes,
            evicted_count: evicted_paths.len() as u64,
        });
        Ok(evicted_paths)
    }

    /// Refresh LRU recency timestamp for a cached preview entry.
    pub fn touch_preview_cache(&mut self, asset_id: &str, now_ms: u64) -> bool {
        let Some(entry) = self.preview_cache.get_mut(asset_id) else {
            return false;
        };
        entry.last_accessed_ms = now_ms;
        true
    }

    /// Build a `media.asset.export` RPC request and transition asset export state to `Exporting`.
    pub fn build_export_request(
        &mut self,
        asset_id: &str,
        destination: &str,
    ) -> Result<RpcRequestSpec, MediaStudioDomainError> {
        let dest = destination.trim();
        if dest.is_empty() || dest.contains('\0') {
            return Err(MediaStudioDomainError::InvalidExportDestination {
                reason: "destination cannot be empty or contain NUL".into(),
            });
        }
        let Some(asset) = self.assets.get_mut(asset_id) else {
            return Err(MediaStudioDomainError::AssetNotFound {
                asset_id: asset_id.to_owned(),
            });
        };
        let state = MediaExportState::Exporting {
            destination: dest.to_owned(),
        };
        asset.export_state = state.clone();
        let spec = self.rpc(
            "media.asset.export",
            json!({
                "assetId": asset_id,
                "destination": dest,
            }),
        );
        self.push_change(MediaStudioChange::ExportUpdated {
            asset_id: asset_id.to_owned(),
            state,
        });
        Ok(spec)
    }

    /// Record completion or failure of an asset export.
    pub fn complete_export(
        &mut self,
        asset_id: &str,
        result: Result<String, String>,
    ) -> Result<(), MediaStudioDomainError> {
        let Some(asset) = self.assets.get_mut(asset_id) else {
            return Err(MediaStudioDomainError::AssetNotFound {
                asset_id: asset_id.to_owned(),
            });
        };
        let state = match result {
            Ok(destination) => MediaExportState::Exported { destination },
            Err(reason) => MediaExportState::Failed { reason },
        };
        asset.export_state = state.clone();
        self.push_change(MediaStudioChange::ExportUpdated {
            asset_id: asset_id.to_owned(),
            state,
        });
        Ok(())
    }

    /// Delete an asset from the gallery and evict any local preview cache entry, returning the delete RPC.
    pub fn build_delete_asset_plan(
        &mut self,
        asset_id: &str,
    ) -> Result<MediaDeletePlan, MediaStudioDomainError> {
        if self.assets.remove(asset_id).is_none() {
            return Err(MediaStudioDomainError::AssetNotFound {
                asset_id: asset_id.to_owned(),
            });
        }
        let evicted_local_path = self.preview_cache.remove(asset_id).and_then(|removed| {
            self.preview_cache_bytes = self.preview_cache_bytes.saturating_sub(removed.byte_size);
            let still_referenced = self
                .preview_cache
                .values()
                .any(|retained| retained.local_path == removed.local_path);
            (!still_referenced).then_some(removed.local_path)
        });
        let request = self.rpc(
            "media.asset.delete",
            json!({
                "assetId": asset_id,
            }),
        );
        self.push_change(MediaStudioChange::AssetDeleted {
            asset_id: asset_id.to_owned(),
        });
        if evicted_local_path.is_some() {
            self.push_change(MediaStudioChange::PreviewCacheUpdated {
                entry_count: self.preview_cache.len() as u64,
                total_bytes: self.preview_cache_bytes,
                evicted_count: 1,
            });
        }
        Ok(MediaDeletePlan {
            asset_id: asset_id.to_owned(),
            request,
            evicted_local_path,
        })
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn pending_changes(&self) -> u64 {
        self.changes.len() as u64
    }

    /// Drain queued changes within `byte_budget` (`0` defaults to `DEFAULT_DRAIN_BATCH_BYTES`).
    pub fn drain_changes(&mut self, byte_budget: u64) -> MediaStudioChangeBatch {
        let budget = if byte_budget == 0 {
            DEFAULT_DRAIN_BATCH_BYTES
        } else {
            byte_budget
        };
        let from_revision = self.delivered_revision;
        let mut drained = Vec::new();
        let mut used = 0u64;
        while let Some((_, front)) = self.changes.front() {
            let cost = front.byte_cost();
            if !drained.is_empty() && used.saturating_add(cost) > budget {
                break;
            }
            if let Some((rev, change)) = self.changes.pop_front() {
                used = used.saturating_add(cost);
                self.delivered_revision = rev;
                drained.push(change);
            }
        }
        MediaStudioChangeBatch {
            from_revision,
            revision: self.delivered_revision,
            changes: drained,
            has_more: !self.changes.is_empty(),
        }
    }

    fn rpc(&self, method: &str, params: serde_json::Value) -> RpcRequestSpec {
        RpcRequestSpec {
            environment_id: self.environment_id.clone(),
            method: method.to_owned(),
            params_json: params.to_string(),
            timeout_ms: None,
        }
    }

    fn push_change(&mut self, change: MediaStudioChange) {
        self.revision = self.revision.saturating_add(1);
        if self.changes.len() >= MAX_PENDING_CHANGES {
            self.changes.pop_front();
        }
        self.changes.push_back((self.revision, change));
    }
}
