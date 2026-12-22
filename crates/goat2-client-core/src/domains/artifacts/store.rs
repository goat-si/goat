//! Multi-environment versioned artifact store with bounded LRU detail/text caches,
//! monotonic live invalidation epochs (`PAR-10`), and conflict-checked wire dispatch.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::export_and_validate::validate_artifact_id;
use super::projection::{group_artifacts, has_pinned_version, pin_toggle, select_version};
use super::types::{
    ARTIFACT_ENVELOPE_SCHEMA_VERSION, ArtifactApplyOutcome, ArtifactCacheLimits,
    ArtifactCachedText, ArtifactChangedEvent, ArtifactDetail, ArtifactListFilter,
    ArtifactListProjection, ArtifactPinToggle, ArtifactRecord, ArtifactStoreError,
    ArtifactVersionRecord, ArtifactWireFrame,
};
use super::wire::{
    ArtifactDeleteInput, ArtifactRestoreInput, ArtifactUpdateInput, build_artifact_delete_frame,
    build_artifact_restore_frame, build_artifact_update_frame,
};

/// Bounded cache telemetry snapshot for one environment.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EnvironmentCacheStats {
    pub environment_id: String,
    pub epoch: i64,
    pub record_count: i32,
    pub detail_count: i32,
    pub text_count: i32,
    pub total_text_bytes: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct TextCacheKey {
    artifact_id: String,
    version_id: String,
    content_sha256: String,
}

#[derive(Debug, Clone)]
struct CachedDetailEntry {
    detail: ArtifactDetail,
    saved_at_ms: i64,
    last_used_seq: u64,
}

#[derive(Debug, Clone)]
struct CachedTextEntry {
    text: String,
    utf8_bytes: usize,
    saved_at_ms: i64,
    last_used_seq: u64,
}

#[derive(Debug, Default)]
struct EnvironmentState {
    epoch: i64,
    next_access_seq: u64,
    records: BTreeMap<String, ArtifactRecord>,
    details: BTreeMap<String, CachedDetailEntry>,
    known_pinned_ids: BTreeSet<String>,
    texts: BTreeMap<TextCacheKey, CachedTextEntry>,
    total_text_bytes: usize,
}

impl EnvironmentState {
    fn bump_epoch(&mut self) -> i64 {
        self.epoch = self.epoch.saturating_add(1);
        self.epoch
    }

    fn next_seq(&mut self) -> u64 {
        self.next_access_seq = self.next_access_seq.saturating_add(1);
        self.next_access_seq
    }

    fn evict_texts_for_artifact(&mut self, artifact_id: &str) -> i32 {
        let doomed: Vec<TextCacheKey> = self
            .texts
            .keys()
            .filter(|k| k.artifact_id == artifact_id)
            .cloned()
            .collect();
        let mut evicted = 0_i32;
        for key in doomed {
            if let Some(entry) = self.texts.remove(&key) {
                self.total_text_bytes = self.total_text_bytes.saturating_sub(entry.utf8_bytes);
                evicted = evicted.saturating_add(1);
            }
        }
        evicted
    }

    fn enforce_detail_limit(&mut self, max_details: usize, keep_id: &str) {
        while self.details.len() > max_details {
            let victim = self
                .details
                .iter()
                .filter(|(id, _)| id.as_str() != keep_id)
                .min_by_key(|(id, entry)| (entry.last_used_seq, id.as_str()))
                .map(|(id, _)| id.clone());
            match victim {
                Some(id) => {
                    self.details.remove(&id);
                }
                None => break,
            }
        }
    }

    fn enforce_text_limits(
        &mut self,
        max_texts: usize,
        max_total_bytes: usize,
        keep_key: &TextCacheKey,
    ) {
        while self.texts.len() > max_texts || self.total_text_bytes > max_total_bytes {
            let victim = self
                .texts
                .iter()
                .filter(|(k, _)| *k != keep_key)
                .min_by_key(|(k, entry)| (entry.last_used_seq, (*k).clone()))
                .map(|(k, _)| k.clone());
            match victim {
                Some(key) => {
                    if let Some(entry) = self.texts.remove(&key) {
                        self.total_text_bytes =
                            self.total_text_bytes.saturating_sub(entry.utf8_bytes);
                    }
                }
                None => break,
            }
        }
    }
}

/// True when both records name the same versions and pins, so a detail of one is right for the other.
pub(super) fn same_versions(a: &ArtifactRecord, b: &ArtifactRecord) -> bool {
    a.latest_version == b.latest_version
        && a.latest_version_id == b.latest_version_id
        && a.version_count == b.version_count
        && a.pinned_count == b.pinned_count
}

/// Multi-environment durable artifact store, bounded cache, and conflict-checked wire dispatcher.
#[derive(Debug, Default)]
pub struct ArtifactStore {
    limits: ArtifactCacheLimits,
    envs: BTreeMap<String, EnvironmentState>,
}

impl ArtifactStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_limits(limits: ArtifactCacheLimits) -> Result<Self, ArtifactStoreError> {
        limits.validate()?;
        Ok(Self {
            limits,
            envs: BTreeMap::new(),
        })
    }

    pub fn limits(&self) -> ArtifactCacheLimits {
        self.limits
    }

    /// Monotonically increasing invalidation epoch for `environment_id` (starts at `0`).
    pub fn epoch_for_environment(&self, environment_id: &str) -> i64 {
        self.envs
            .get(environment_id.trim())
            .map(|state| state.epoch)
            .unwrap_or(0)
    }

    /// Applies a live `artifact_updated` / `artifact_changed` event, bumping the environment epoch
    /// and invalidating stale detail or evicted delete entries.
    pub fn apply_artifact_changed_event(
        &mut self,
        environment_id: &str,
        event: ArtifactChangedEvent,
        now_ms: i64,
    ) -> Result<ArtifactApplyOutcome, ArtifactStoreError> {
        let env_id = validate_non_empty_field("environmentId", environment_id)?;
        validate_artifact_id(&event.artifact.artifact_id)?;
        let artifact_id = event.artifact.artifact_id.clone();

        let state = self.envs.entry(env_id.to_owned()).or_default();
        let epoch = state.bump_epoch();

        if event.deleted {
            state.records.remove(&artifact_id);
            let detail_invalidated = state.details.remove(&artifact_id).is_some();
            state.known_pinned_ids.remove(&artifact_id);
            let texts_evicted = state.evict_texts_for_artifact(&artifact_id);
            return Ok(ArtifactApplyOutcome {
                environment_id: env_id.to_owned(),
                artifact_id,
                epoch,
                deleted: true,
                detail_invalidated,
                texts_evicted,
            });
        }

        let mut detail_invalidated = false;
        let version_or_pin_changed = state
            .details
            .get(&artifact_id)
            .is_some_and(|cached| !same_versions(&cached.detail.artifact, &event.artifact));

        if version_or_pin_changed {
            state.details.remove(&artifact_id);
            detail_invalidated = true;
            if event.artifact.pinned_count > 0 {
                state.known_pinned_ids.insert(artifact_id.clone());
            } else {
                state.known_pinned_ids.remove(&artifact_id);
            }
        } else if let Some(cached) = state.details.get_mut(&artifact_id) {
            cached.detail.artifact = event.artifact.clone();
            cached.saved_at_ms = now_ms;
        } else if event.artifact.pinned_count > 0 {
            state.known_pinned_ids.insert(artifact_id.clone());
        } else {
            state.known_pinned_ids.remove(&artifact_id);
        }

        state.records.insert(artifact_id.clone(), event.artifact);

        Ok(ArtifactApplyOutcome {
            environment_id: env_id.to_owned(),
            artifact_id,
            epoch,
            deleted: false,
            detail_invalidated,
            texts_evicted: 0,
        })
    }

    /// Parses a raw `artifact_updated` / `artifact_changed` JSON payload and applies it.
    pub fn apply_artifact_changed_json(
        &mut self,
        environment_id: &str,
        event_json: &str,
        now_ms: i64,
    ) -> Result<ArtifactApplyOutcome, ArtifactStoreError> {
        let event = Self::parse_changed_event(event_json)?;
        self.apply_artifact_changed_event(environment_id, event, now_ms)
    }

    pub(super) fn parse_changed_event(
        event_json: &str,
    ) -> Result<ArtifactChangedEvent, ArtifactStoreError> {
        let raw: Value =
            serde_json::from_str(event_json).map_err(|e| ArtifactStoreError::InvalidInput {
                field: "eventJson",
                reason: e.to_string(),
            })?;
        let obj = raw
            .as_object()
            .ok_or_else(|| ArtifactStoreError::InvalidInput {
                field: "eventJson",
                reason: "must be a JSON object".to_owned(),
            })?;
        if let Some(frame_type) = obj.get("type").and_then(Value::as_str)
            && !matches!(frame_type, "artifact_updated" | "artifact_changed")
        {
            return Err(ArtifactStoreError::ContractViolation {
                code: "unexpected_event_type".to_owned(),
                reason: format!(
                    "expected `artifact_updated` or `artifact_changed`, got `{frame_type}`"
                ),
            });
        }
        serde_json::from_value(raw).map_err(|e| ArtifactStoreError::InvalidInput {
            field: "eventJson",
            reason: e.to_string(),
        })
    }

    /// Every known record of an environment, by artifact id.
    pub(super) fn records(&self, environment_id: &str) -> Vec<&ArtifactRecord> {
        self.envs
            .get(environment_id)
            .map(|state| state.records.values().collect())
            .unwrap_or_default()
    }

    /// Adds a record read from the offline copy. Nothing was invalidated, so the epoch stays.
    pub(super) fn restore_record(&mut self, environment_id: &str, record: ArtifactRecord) {
        let state = self.envs.entry(environment_id.to_owned()).or_default();
        if record.pinned_count > 0 {
            state.known_pinned_ids.insert(record.artifact_id.clone());
        }
        state.records.insert(record.artifact_id.clone(), record);
    }

    /// Adds a detail read from the offline copy, with the time it was saved. The epoch stays.
    pub(super) fn restore_detail(
        &mut self,
        environment_id: &str,
        detail: ArtifactDetail,
        saved_at_ms: i64,
    ) {
        let max_details = self.limits.max_details_per_env as usize;
        let state = self.envs.entry(environment_id.to_owned()).or_default();
        let artifact_id = detail.artifact.artifact_id.clone();
        if has_pinned_version(&detail) {
            state.known_pinned_ids.insert(artifact_id.clone());
        }
        let last_used_seq = state.next_seq();
        state.details.insert(
            artifact_id.clone(),
            CachedDetailEntry {
                detail,
                saved_at_ms,
                last_used_seq,
            },
        );
        state.enforce_detail_limit(max_details, &artifact_id);
    }

    pub(super) fn saved_detail(
        &self,
        environment_id: &str,
        artifact_id: &str,
    ) -> Option<(&ArtifactDetail, i64)> {
        let entry = self.envs.get(environment_id)?.details.get(artifact_id)?;
        Some((&entry.detail, entry.saved_at_ms))
    }

    /// Reconciles a list read into the environment cache (matching RN `writeList` semantics).
    ///
    /// When `complete == true`, artifacts absent from `records` were deleted on the host, so their
    /// records, cached details, and cached texts are evicted. When `complete == false` (page cap
    /// reached), previously cached artifacts are preserved for offline use.
    pub fn apply_list_snapshot(
        &mut self,
        environment_id: &str,
        records: Vec<ArtifactRecord>,
        complete: bool,
        now_ms: i64,
    ) -> Result<i64, ArtifactStoreError> {
        let env_id = validate_non_empty_field("environmentId", environment_id)?;
        for record in &records {
            validate_artifact_id(&record.artifact_id)?;
        }

        let state = self.envs.entry(env_id.to_owned()).or_default();
        let incoming_ids: BTreeSet<String> =
            records.iter().map(|r| r.artifact_id.clone()).collect();

        for record in records {
            let aid = record.artifact_id.clone();
            let detail_stale = state
                .details
                .get(&aid)
                .is_some_and(|cached| !same_versions(&cached.detail.artifact, &record));
            if detail_stale {
                state.details.remove(&aid);
            } else if let Some(cached) = state.details.get_mut(&aid) {
                cached.detail.artifact = record.clone();
                cached.saved_at_ms = now_ms;
            }
            if record.pinned_count > 0 {
                state.known_pinned_ids.insert(aid.clone());
            } else if !state.details.contains_key(&aid) {
                state.known_pinned_ids.remove(&aid);
            }
            state.records.insert(aid, record);
        }

        if complete {
            let removed_ids: Vec<String> = state
                .records
                .keys()
                .filter(|id| !incoming_ids.contains(*id))
                .cloned()
                .collect();
            for id in removed_ids {
                state.records.remove(&id);
                state.details.remove(&id);
                state.known_pinned_ids.remove(&id);
                state.evict_texts_for_artifact(&id);
            }
        }

        Ok(state.bump_epoch())
    }

    /// Caches an `ArtifactDetail` (metadata + retained versions sorted newest-first) within LRU bounds.
    pub fn apply_detail_snapshot(
        &mut self,
        environment_id: &str,
        mut detail: ArtifactDetail,
        now_ms: i64,
    ) -> Result<i64, ArtifactStoreError> {
        let env_id = validate_non_empty_field("environmentId", environment_id)?;
        validate_artifact_id(&detail.artifact.artifact_id)?;
        let artifact_id = detail.artifact.artifact_id.clone();

        detail.versions.sort_by(|a, b| {
            b.version
                .cmp(&a.version)
                .then_with(|| a.version_id.cmp(&b.version_id))
        });

        let pinned_count =
            i32::try_from(detail.versions.iter().filter(|v| v.pinned).count()).unwrap_or(i32::MAX);
        detail.artifact.pinned_count = pinned_count;
        if detail.artifact.version_count.is_none() && !detail.versions.is_empty() {
            detail.artifact.version_count = i32::try_from(detail.versions.len()).ok();
        }

        let max_details = self.limits.max_details_per_env as usize;
        let state = self.envs.entry(env_id.to_owned()).or_default();
        if has_pinned_version(&detail) {
            state.known_pinned_ids.insert(artifact_id.clone());
        } else {
            state.known_pinned_ids.remove(&artifact_id);
        }

        state
            .records
            .insert(artifact_id.clone(), detail.artifact.clone());
        let seq = state.next_seq();
        state.details.insert(
            artifact_id.clone(),
            CachedDetailEntry {
                detail,
                saved_at_ms: now_ms,
                last_used_seq: seq,
            },
        );
        state.enforce_detail_limit(max_details, &artifact_id);

        Ok(state.bump_epoch())
    }

    /// Stores immutable text keyed by `(environment_id, artifact_id, version_id, content_sha256)`.
    ///
    /// Returns `Ok(false)` without failing when `text` exceeds `limits.max_text_bytes` (live view
    /// remains unaffected while respecting the offline cache cap).
    pub fn put_text(
        &mut self,
        environment_id: &str,
        artifact_id: &str,
        version_id: &str,
        content_sha256: &str,
        text: String,
        now_ms: i64,
    ) -> Result<bool, ArtifactStoreError> {
        let env_id = validate_non_empty_field("environmentId", environment_id)?;
        let aid = validate_artifact_id(artifact_id)?;
        let vid = validate_non_empty_field("versionId", version_id)?;
        let sha = validate_non_empty_field("contentSha256", content_sha256)?;

        let utf8_bytes = text.len();
        if utf8_bytes > self.limits.max_text_bytes as usize {
            return Ok(false);
        }

        let key = TextCacheKey {
            artifact_id: aid.to_owned(),
            version_id: vid.to_owned(),
            content_sha256: sha.to_owned(),
        };
        let max_texts = self.limits.max_texts_per_env as usize;
        let max_total = self.limits.max_total_text_bytes_per_env as usize;

        let state = self.envs.entry(env_id.to_owned()).or_default();
        if let Some(prev) = state.texts.remove(&key) {
            state.total_text_bytes = state.total_text_bytes.saturating_sub(prev.utf8_bytes);
        }
        let seq = state.next_seq();
        state.total_text_bytes = state.total_text_bytes.saturating_add(utf8_bytes);
        state.texts.insert(
            key.clone(),
            CachedTextEntry {
                text,
                utf8_bytes,
                saved_at_ms: now_ms,
                last_used_seq: seq,
            },
        );
        state.enforce_text_limits(max_texts, max_total, &key);
        Ok(true)
    }

    /// Reads a cached version text and refreshes its LRU recency.
    pub fn get_text(
        &mut self,
        environment_id: &str,
        artifact_id: &str,
        version_id: &str,
        content_sha256: &str,
    ) -> Option<ArtifactCachedText> {
        let state = self.envs.get_mut(environment_id.trim())?;
        let key = TextCacheKey {
            artifact_id: artifact_id.to_owned(),
            version_id: version_id.to_owned(),
            content_sha256: content_sha256.to_owned(),
        };
        if !state.texts.contains_key(&key) {
            return None;
        }
        let seq = state.next_seq();
        let entry = state.texts.get_mut(&key)?;
        entry.last_used_seq = seq;
        Some(ArtifactCachedText {
            artifact_id: key.artifact_id,
            version_id: key.version_id,
            content_sha256: key.content_sha256,
            text: entry.text.clone(),
            utf8_bytes: entry.utf8_bytes as i64,
            saved_at_ms: entry.saved_at_ms,
        })
    }

    pub fn get_record(&self, environment_id: &str, artifact_id: &str) -> Option<&ArtifactRecord> {
        self.envs
            .get(environment_id.trim())?
            .records
            .get(artifact_id)
    }

    pub fn get_detail(&self, environment_id: &str, artifact_id: &str) -> Option<&ArtifactDetail> {
        self.envs
            .get(environment_id.trim())?
            .details
            .get(artifact_id)
            .map(|entry| &entry.detail)
    }

    /// Returns cached version history (newest first) for `(environment_id, artifact_id)`.
    pub fn versions_for_artifact(
        &self,
        environment_id: &str,
        artifact_id: &str,
    ) -> Vec<ArtifactVersionRecord> {
        self.get_detail(environment_id, artifact_id)
            .map(|d| d.versions.clone())
            .unwrap_or_default()
    }

    /// Picks the requested version (or latest) from the cached detail for `(environment_id, artifact_id)`.
    pub fn select_cached_version(
        &self,
        environment_id: &str,
        artifact_id: &str,
        wanted: Option<i32>,
    ) -> Option<ArtifactVersionRecord> {
        let detail = self.get_detail(environment_id, artifact_id)?;
        select_version(&detail.versions, wanted).cloned()
    }

    /// Removes a single artifact (metadata, detail, and all cached texts) and bumps the epoch.
    pub fn remove_artifact(
        &mut self,
        environment_id: &str,
        artifact_id: &str,
    ) -> Result<i64, ArtifactStoreError> {
        let env_id = validate_non_empty_field("environmentId", environment_id)?;
        let aid = validate_artifact_id(artifact_id)?;
        let state = self.envs.entry(env_id.to_owned()).or_default();
        state.records.remove(aid);
        state.details.remove(aid);
        state.known_pinned_ids.remove(aid);
        state.evict_texts_for_artifact(aid);
        Ok(state.bump_epoch())
    }

    /// Scoped eviction for one environment (matches `useArtifactCache.ts` clear/denial semantics).
    /// Monotonically bumps the environment epoch so stale handles observe invalidation.
    pub fn clear_environment(&mut self, environment_id: &str) -> Result<i64, ArtifactStoreError> {
        let env_id = validate_non_empty_field("environmentId", environment_id)?;
        let state = self.envs.entry(env_id.to_owned()).or_default();
        state.records.clear();
        state.details.clear();
        state.known_pinned_ids.clear();
        state.texts.clear();
        state.total_text_bytes = 0;
        Ok(state.bump_epoch())
    }

    /// Deterministically projects the filtered list (pinned first, updated_at desc) with current epoch.
    pub fn project_list(
        &self,
        environment_id: &str,
        filter: &ArtifactListFilter,
    ) -> ArtifactListProjection {
        let env_id = environment_id.trim();
        let Some(state) = self.envs.get(env_id) else {
            return ArtifactListProjection {
                schema_version: ARTIFACT_ENVELOPE_SCHEMA_VERSION,
                environment_id: env_id.to_owned(),
                epoch: 0,
                total_count: 0,
                pinned: Vec::new(),
                recent: Vec::new(),
                ordered: Vec::new(),
            };
        };

        let records: Vec<ArtifactRecord> = state.records.values().cloned().collect();
        let groups = group_artifacts(&records, &state.known_pinned_ids, filter);
        let mut ordered = Vec::with_capacity(groups.pinned.len() + groups.recent.len());
        ordered.extend(groups.pinned.iter().cloned());
        ordered.extend(groups.recent.iter().cloned());
        let total_count = i32::try_from(ordered.len()).unwrap_or(i32::MAX);

        ArtifactListProjection {
            schema_version: ARTIFACT_ENVELOPE_SCHEMA_VERSION,
            environment_id: env_id.to_owned(),
            epoch: state.epoch,
            total_count,
            pinned: groups.pinned,
            recent: groups.recent,
            ordered,
        }
    }

    /// Deterministically projects all artifacts belonging to one thread (pinned first, updated_at desc).
    pub fn project_thread_artifacts(
        &self,
        environment_id: &str,
        thread_id: &str,
    ) -> ArtifactListProjection {
        self.project_list(
            environment_id,
            &ArtifactListFilter {
                thread_id: Some(thread_id.to_owned()),
                ..Default::default()
            },
        )
    }

    /// Computes pin toggle state for a cached artifact version.
    pub fn pin_toggle_for_artifact(
        &self,
        environment_id: &str,
        artifact_id: &str,
        version: i32,
        connected: bool,
    ) -> ArtifactPinToggle {
        let versions = self.versions_for_artifact(environment_id, artifact_id);
        pin_toggle(&versions, version, connected)
    }

    /// Detects `expectedVersion` staleness against the locally cached `latest_version` before dispatch.
    pub fn check_expected_version(
        &self,
        environment_id: &str,
        artifact_id: &str,
        expected_version: i32,
    ) -> Result<(), ArtifactStoreError> {
        if expected_version < 1 {
            return Err(ArtifactStoreError::InvalidInput {
                field: "expectedVersion",
                reason: "must be >= 1".to_owned(),
            });
        }
        if let Some(record) = self.get_record(environment_id, artifact_id)
            && record.latest_version != expected_version
        {
            return Err(ArtifactStoreError::VersionConflict {
                artifact_id: artifact_id.to_owned(),
                expected_version,
                actual_version: record.latest_version,
            });
        }
        Ok(())
    }

    /// Checks `expectedVersion` against cached metadata and builds a closed-schema `artifact_update` frame.
    pub fn build_checked_update_frame(
        &self,
        environment_id: &str,
        req_id: &str,
        client_request_id: &str,
        input: &ArtifactUpdateInput,
    ) -> Result<ArtifactWireFrame, ArtifactStoreError> {
        let env_id = validate_non_empty_field("environmentId", environment_id)?;
        validate_artifact_id(&input.artifact_id)?;
        self.check_expected_version(env_id, &input.artifact_id, input.expected_version)?;
        build_artifact_update_frame(req_id, client_request_id, input)
    }

    /// Checks `expectedVersion` against cached metadata and builds a closed-schema `artifact_delete` frame.
    pub fn build_checked_delete_frame(
        &self,
        environment_id: &str,
        req_id: &str,
        client_request_id: &str,
        input: &ArtifactDeleteInput,
    ) -> Result<ArtifactWireFrame, ArtifactStoreError> {
        let env_id = validate_non_empty_field("environmentId", environment_id)?;
        validate_artifact_id(&input.artifact_id)?;
        self.check_expected_version(env_id, &input.artifact_id, input.expected_version)?;
        build_artifact_delete_frame(req_id, client_request_id, input)
    }

    /// Checks `expectedVersion` against cached metadata and builds a closed-schema `artifact_restore` frame.
    pub fn build_checked_restore_frame(
        &self,
        environment_id: &str,
        req_id: &str,
        client_request_id: &str,
        input: &ArtifactRestoreInput,
    ) -> Result<ArtifactWireFrame, ArtifactStoreError> {
        let env_id = validate_non_empty_field("environmentId", environment_id)?;
        validate_artifact_id(&input.artifact_id)?;
        self.check_expected_version(env_id, &input.artifact_id, input.expected_version)?;
        build_artifact_restore_frame(req_id, client_request_id, input)
    }

    /// Returns bounded cache statistics for one environment.
    pub fn stats_for_environment(&self, environment_id: &str) -> EnvironmentCacheStats {
        let env_id = environment_id.trim();
        let Some(state) = self.envs.get(env_id) else {
            return EnvironmentCacheStats {
                environment_id: env_id.to_owned(),
                ..Default::default()
            };
        };
        EnvironmentCacheStats {
            environment_id: env_id.to_owned(),
            epoch: state.epoch,
            record_count: i32::try_from(state.records.len()).unwrap_or(i32::MAX),
            detail_count: i32::try_from(state.details.len()).unwrap_or(i32::MAX),
            text_count: i32::try_from(state.texts.len()).unwrap_or(i32::MAX),
            total_text_bytes: state.total_text_bytes as i64,
        }
    }
}

fn validate_non_empty_field<'a>(
    field: &'static str,
    raw: &'a str,
) -> Result<&'a str, ArtifactStoreError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || raw.chars().any(char::is_control) {
        return Err(ArtifactStoreError::InvalidInput {
            field,
            reason: "cannot be empty or contain control characters".to_owned(),
        });
    }
    Ok(trimmed)
}
