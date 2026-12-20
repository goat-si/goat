//! Thin UniFFI handle for `goat2_client_core::domains::artifacts::ArtifactStore` (`MIG-18` + `PAR-10`).
//!
//! ABI Diet Rule (Arch-Audit-5 §2.2):
//! - Zero unsigned integers (`u64`/`u32`) on UniFFI records, errors, or methods (strictly signed `i64`/`i32`).
//! - Medium/cold projections cross FFI in compact versioned JSON envelopes (`schema_version = 1`).
//! - Zero `.unwrap()` / `.expect()` in production paths; poisoned mutexes fail closed with `Poisoned`.

use std::sync::{Arc, Mutex, MutexGuard};

use goat2_client_core::domains::artifacts::{
    ARTIFACT_ENVELOPE_SCHEMA_VERSION, ArtifactCacheLimits, ArtifactCreateInput,
    ArtifactDeleteInput, ArtifactDetail, ArtifactExportDescriptor, ArtifactListFilter,
    ArtifactListInput, ArtifactPagedReadInput, ArtifactPinInput, ArtifactPromoteInput,
    ArtifactReadTextInput, ArtifactRecord, ArtifactRenameInput, ArtifactRestoreInput,
    ArtifactStarInput, ArtifactStore, ArtifactStoreError, ArtifactUpdateInput, ArtifactWireFrame,
    build_artifact_create_frame, build_artifact_get_frame, build_artifact_list_frame,
    build_artifact_paged_read_rpc, build_artifact_promote_frame, build_artifact_read_text_frame,
    build_artifact_rename_frame, build_artifact_set_pinned_frame, build_artifact_set_starred_frame,
    build_subscribe_artifacts_frame, project_turn_artifact, resolve_export_descriptor,
    slice_artifact_text_page, validate_artifact_wire_frame,
};
use serde::Serialize;

/// Typed error surface for `ArtifactStoreHandle` (strictly signed numeric fields).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum FfiArtifactError {
    #[error("invalid input: {reason}")]
    InvalidInput { reason: String },
    #[error("not found: {reason}")]
    NotFound { reason: String },
    #[error(
        "version conflict on `{artifact_id}`: expected v{expected_version}, cached v{actual_version}"
    )]
    VersionConflict {
        artifact_id: String,
        expected_version: i32,
        actual_version: i32,
    },
    #[error("capacity exceeded: {reason}")]
    CapacityExceeded { reason: String },
    #[error("contract violation `{code}`: {reason}")]
    ContractViolation { code: String, reason: String },
    #[error("artifact store handle poisoned; rebuild handle and resync")]
    Poisoned,
}

impl From<ArtifactStoreError> for FfiArtifactError {
    fn from(err: ArtifactStoreError) -> Self {
        match err {
            ArtifactStoreError::InvalidInput { field, reason } => Self::InvalidInput {
                reason: format!("{field}: {reason}"),
            },
            ArtifactStoreError::NotFound {
                environment_id,
                artifact_id,
            } => Self::NotFound {
                reason: format!("{artifact_id} in {environment_id}"),
            },
            ArtifactStoreError::VersionConflict {
                artifact_id,
                expected_version,
                actual_version,
            } => Self::VersionConflict {
                artifact_id,
                expected_version,
                actual_version,
            },
            ArtifactStoreError::CapacityExceeded { bytes, max } => Self::CapacityExceeded {
                reason: format!("{bytes} > {max}"),
            },
            ArtifactStoreError::ContractViolation { code, reason } => {
                Self::ContractViolation { code, reason }
            }
        }
    }
}

/// Configurable per-environment cache bounds (strictly signed `i32`/`i64`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct FfiArtifactCacheLimits {
    pub max_details_per_env: i32,
    pub max_texts_per_env: i32,
    pub max_text_bytes: i64,
    pub max_total_text_bytes_per_env: i64,
}

impl From<FfiArtifactCacheLimits> for ArtifactCacheLimits {
    fn from(v: FfiArtifactCacheLimits) -> Self {
        Self {
            max_details_per_env: v.max_details_per_env,
            max_texts_per_env: v.max_texts_per_env,
            max_text_bytes: v.max_text_bytes,
            max_total_text_bytes_per_env: v.max_total_text_bytes_per_env,
        }
    }
}

impl From<ArtifactCacheLimits> for FfiArtifactCacheLimits {
    fn from(v: ArtifactCacheLimits) -> Self {
        Self {
            max_details_per_env: v.max_details_per_env,
            max_texts_per_env: v.max_texts_per_env,
            max_text_bytes: v.max_text_bytes,
            max_total_text_bytes_per_env: v.max_total_text_bytes_per_env,
        }
    }
}

/// Safe export filename, extension, MIME type, language, and viewer mode descriptor.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiArtifactExportSpec {
    pub filename: String,
    pub extension: String,
    pub mime_type: String,
    pub language: String,
    pub viewer_mode: String,
}

impl From<ArtifactExportDescriptor> for FfiArtifactExportSpec {
    fn from(v: ArtifactExportDescriptor) -> Self {
        Self {
            filename: v.filename,
            extension: v.extension,
            mime_type: v.mime_type,
            language: v.language,
            viewer_mode: v.viewer_mode.as_str().to_owned(),
        }
    }
}

/// Compact versioned JSON envelope for artifact store projections (`schema_version = 1`).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiArtifactEnvelope {
    pub schema_version: i32,
    pub epoch: i64,
    pub payload_json: String,
}

/// Validated closed-schema outbound JSON frame or paged RPC payload.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiArtifactWireFrame {
    pub schema_version: i32,
    pub method: String,
    pub client_request_id: String,
    pub payload_json: String,
    pub phone_allowed: bool,
    pub required_scope: Option<String>,
}

impl From<ArtifactWireFrame> for FfiArtifactWireFrame {
    fn from(v: ArtifactWireFrame) -> Self {
        Self {
            schema_version: v.schema_version,
            method: v.method,
            client_request_id: v.client_request_id,
            payload_json: v.payload_json,
            phone_allowed: v.phone_allowed,
            required_scope: v.required_scope,
        }
    }
}

#[derive(Debug, Default, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SlicePageParams {
    #[serde(default)]
    start_line: Option<i32>,
    #[serde(default)]
    start_byte: Option<i32>,
    #[serde(default)]
    end_line: Option<i32>,
    #[serde(default)]
    max_bytes: Option<i32>,
}

/// Returns default per-environment artifact cache limits.
#[uniffi::export]
pub fn artifact_default_cache_limits() -> FfiArtifactCacheLimits {
    ArtifactCacheLimits::default().into()
}

/// Resolves safe export filename, extension, MIME type, source language, and viewer mode.
#[uniffi::export]
pub fn artifact_resolve_export_spec(title: String, kind: String) -> FfiArtifactExportSpec {
    resolve_export_descriptor(&title, &kind).into()
}

/// Validates a serialized closed-schema artifact WebSocket `ClientFrame` JSON payload.
#[uniffi::export]
pub fn artifact_validate_wire_frame(
    frame_json: String,
    phone_only: bool,
) -> Result<FfiArtifactWireFrame, FfiArtifactError> {
    validate_artifact_wire_frame(&frame_json, phone_only)
        .map(Into::into)
        .map_err(Into::into)
}

/// Thread-safe UniFFI facade over [`ArtifactStore`].
#[derive(uniffi::Object)]
pub struct ArtifactStoreHandle {
    state: Mutex<ArtifactStore>,
}

impl ArtifactStoreHandle {
    fn lock_store(&self) -> Result<MutexGuard<'_, ArtifactStore>, FfiArtifactError> {
        self.state.lock().map_err(|_| FfiArtifactError::Poisoned)
    }

    fn encode_envelope<T: Serialize>(
        epoch: i64,
        value: &T,
    ) -> Result<FfiArtifactEnvelope, FfiArtifactError> {
        let payload_json =
            serde_json::to_string(value).map_err(|e| FfiArtifactError::InvalidInput {
                reason: format!("serialize envelope failed: {e}"),
            })?;
        Ok(FfiArtifactEnvelope {
            schema_version: ARTIFACT_ENVELOPE_SCHEMA_VERSION,
            epoch,
            payload_json,
        })
    }

    fn decode_params<T: serde::de::DeserializeOwned>(
        params_json: &str,
    ) -> Result<T, FfiArtifactError> {
        serde_json::from_str(params_json).map_err(|e| FfiArtifactError::InvalidInput {
            reason: format!("paramsJson: {e}"),
        })
    }
}

#[uniffi::export]
impl ArtifactStoreHandle {
    #[uniffi::constructor]
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(ArtifactStore::new()),
        })
    }

    #[uniffi::constructor]
    pub fn with_limits(limits: FfiArtifactCacheLimits) -> Result<Arc<Self>, FfiArtifactError> {
        let store = ArtifactStore::with_limits(limits.into())?;
        Ok(Arc::new(Self {
            state: Mutex::new(store),
        }))
    }

    pub fn epoch_for_environment(&self, environment_id: String) -> Result<i64, FfiArtifactError> {
        Ok(self.lock_store()?.epoch_for_environment(&environment_id))
    }

    pub fn apply_artifact_changed_event(
        &self,
        environment_id: String,
        event_json: String,
        now_ms: i64,
    ) -> Result<FfiArtifactEnvelope, FfiArtifactError> {
        let mut guard = self.lock_store()?;
        let outcome = guard.apply_artifact_changed_json(&environment_id, &event_json, now_ms)?;
        Self::encode_envelope(outcome.epoch, &outcome)
    }

    pub fn apply_list_snapshot_json(
        &self,
        environment_id: String,
        records_json: String,
        complete: bool,
        now_ms: i64,
    ) -> Result<FfiArtifactEnvelope, FfiArtifactError> {
        let records: Vec<ArtifactRecord> = Self::decode_params(&records_json)?;
        let mut guard = self.lock_store()?;
        let epoch = guard.apply_list_snapshot(&environment_id, records, complete, now_ms)?;
        let stats = guard.stats_for_environment(&environment_id);
        Self::encode_envelope(epoch, &stats)
    }

    pub fn apply_detail_snapshot_json(
        &self,
        environment_id: String,
        detail_json: String,
        now_ms: i64,
    ) -> Result<FfiArtifactEnvelope, FfiArtifactError> {
        let detail: ArtifactDetail = Self::decode_params(&detail_json)?;
        let artifact_id = detail.artifact.artifact_id.clone();
        let mut guard = self.lock_store()?;
        let epoch = guard.apply_detail_snapshot(&environment_id, detail, now_ms)?;
        let stored = guard.get_detail(&environment_id, &artifact_id);
        Self::encode_envelope(epoch, &stored)
    }

    pub fn put_text(
        &self,
        environment_id: String,
        artifact_id: String,
        version_id: String,
        content_sha256: String,
        text: String,
        now_ms: i64,
    ) -> Result<bool, FfiArtifactError> {
        let mut guard = self.lock_store()?;
        guard
            .put_text(
                &environment_id,
                &artifact_id,
                &version_id,
                &content_sha256,
                text,
                now_ms,
            )
            .map_err(Into::into)
    }

    pub fn get_text_envelope(
        &self,
        environment_id: String,
        artifact_id: String,
        version_id: String,
        content_sha256: String,
    ) -> Result<Option<FfiArtifactEnvelope>, FfiArtifactError> {
        let mut guard = self.lock_store()?;
        let epoch = guard.epoch_for_environment(&environment_id);
        let Some(cached) =
            guard.get_text(&environment_id, &artifact_id, &version_id, &content_sha256)
        else {
            return Ok(None);
        };
        Self::encode_envelope(epoch, &cached).map(Some)
    }

    pub fn get_detail_envelope(
        &self,
        environment_id: String,
        artifact_id: String,
    ) -> Result<Option<FfiArtifactEnvelope>, FfiArtifactError> {
        let guard = self.lock_store()?;
        let epoch = guard.epoch_for_environment(&environment_id);
        let Some(detail) = guard.get_detail(&environment_id, &artifact_id) else {
            return Ok(None);
        };
        Self::encode_envelope(epoch, detail).map(Some)
    }

    pub fn remove_artifact(
        &self,
        environment_id: String,
        artifact_id: String,
    ) -> Result<i64, FfiArtifactError> {
        self.lock_store()?
            .remove_artifact(&environment_id, &artifact_id)
            .map_err(Into::into)
    }

    pub fn clear_environment(&self, environment_id: String) -> Result<i64, FfiArtifactError> {
        self.lock_store()?
            .clear_environment(&environment_id)
            .map_err(Into::into)
    }

    pub fn project_list_envelope(
        &self,
        environment_id: String,
        search_query: String,
        kind_filter: Option<String>,
        thread_id: Option<String>,
        project_id: Option<String>,
        starred_only: bool,
    ) -> Result<FfiArtifactEnvelope, FfiArtifactError> {
        let guard = self.lock_store()?;
        let filter = ArtifactListFilter {
            search_query,
            kind: kind_filter,
            thread_id,
            project_id,
            starred_only,
        };
        let projection = guard.project_list(&environment_id, &filter);
        Self::encode_envelope(projection.epoch, &projection)
    }

    pub fn project_thread_artifacts_envelope(
        &self,
        environment_id: String,
        thread_id: String,
    ) -> Result<FfiArtifactEnvelope, FfiArtifactError> {
        let guard = self.lock_store()?;
        let projection = guard.project_thread_artifacts(&environment_id, &thread_id);
        Self::encode_envelope(projection.epoch, &projection)
    }

    pub fn project_turn_artifact_envelope(
        &self,
        tool_name: String,
        input_json: String,
        output_json: String,
        source_item_id: String,
    ) -> Result<Option<FfiArtifactEnvelope>, FfiArtifactError> {
        let Some(projected) =
            project_turn_artifact(&tool_name, &input_json, &output_json, &source_item_id)
        else {
            return Ok(None);
        };
        Self::encode_envelope(0, &projected).map(Some)
    }

    pub fn pin_toggle_envelope(
        &self,
        environment_id: String,
        artifact_id: String,
        version: i32,
        connected: bool,
    ) -> Result<FfiArtifactEnvelope, FfiArtifactError> {
        let guard = self.lock_store()?;
        let epoch = guard.epoch_for_environment(&environment_id);
        let toggle =
            guard.pin_toggle_for_artifact(&environment_id, &artifact_id, version, connected);
        Self::encode_envelope(epoch, &toggle)
    }

    pub fn slice_cached_text_envelope(
        &self,
        environment_id: String,
        artifact_id: String,
        version_id: String,
        content_sha256: String,
        params_json: String,
    ) -> Result<Option<FfiArtifactEnvelope>, FfiArtifactError> {
        let params: SlicePageParams = Self::decode_params(&params_json)?;
        let mut guard = self.lock_store()?;
        let epoch = guard.epoch_for_environment(&environment_id);
        let Some(cached) =
            guard.get_text(&environment_id, &artifact_id, &version_id, &content_sha256)
        else {
            return Ok(None);
        };
        let page = slice_artifact_text_page(
            &cached.text,
            params.start_line,
            params.start_byte,
            params.end_line,
            params.max_bytes,
        )?;
        Self::encode_envelope(epoch, &page).map(Some)
    }

    pub fn stats_envelope(
        &self,
        environment_id: String,
    ) -> Result<FfiArtifactEnvelope, FfiArtifactError> {
        let guard = self.lock_store()?;
        let stats = guard.stats_for_environment(&environment_id);
        Self::encode_envelope(stats.epoch, &stats)
    }

    pub fn build_subscribe_artifacts_frame(
        &self,
        sub_id: String,
    ) -> Result<FfiArtifactWireFrame, FfiArtifactError> {
        Ok(build_subscribe_artifacts_frame(&sub_id)?.into())
    }

    pub fn build_list_frame(
        &self,
        req_id: String,
        client_request_id: String,
        params_json: String,
    ) -> Result<FfiArtifactWireFrame, FfiArtifactError> {
        let input: ArtifactListInput = Self::decode_params(&params_json)?;
        Ok(build_artifact_list_frame(&req_id, &client_request_id, &input)?.into())
    }

    pub fn build_get_frame(
        &self,
        req_id: String,
        client_request_id: String,
        artifact_id: String,
    ) -> Result<FfiArtifactWireFrame, FfiArtifactError> {
        Ok(build_artifact_get_frame(&req_id, &client_request_id, &artifact_id)?.into())
    }

    pub fn build_read_text_frame(
        &self,
        req_id: String,
        client_request_id: String,
        params_json: String,
    ) -> Result<FfiArtifactWireFrame, FfiArtifactError> {
        let input: ArtifactReadTextInput = Self::decode_params(&params_json)?;
        Ok(build_artifact_read_text_frame(&req_id, &client_request_id, &input)?.into())
    }

    pub fn build_paged_read_rpc(
        &self,
        client_request_id: String,
        params_json: String,
    ) -> Result<FfiArtifactWireFrame, FfiArtifactError> {
        let input: ArtifactPagedReadInput = Self::decode_params(&params_json)?;
        Ok(build_artifact_paged_read_rpc(&client_request_id, &input)?.into())
    }

    pub fn build_create_frame(
        &self,
        req_id: String,
        client_request_id: String,
        params_json: String,
    ) -> Result<FfiArtifactWireFrame, FfiArtifactError> {
        let input: ArtifactCreateInput = Self::decode_params(&params_json)?;
        Ok(build_artifact_create_frame(&req_id, &client_request_id, &input)?.into())
    }

    pub fn build_update_frame(
        &self,
        environment_id: String,
        req_id: String,
        client_request_id: String,
        params_json: String,
    ) -> Result<FfiArtifactWireFrame, FfiArtifactError> {
        let input: ArtifactUpdateInput = Self::decode_params(&params_json)?;
        Ok(self
            .lock_store()?
            .build_checked_update_frame(&environment_id, &req_id, &client_request_id, &input)?
            .into())
    }

    pub fn build_promote_frame(
        &self,
        req_id: String,
        client_request_id: String,
        params_json: String,
    ) -> Result<FfiArtifactWireFrame, FfiArtifactError> {
        let input: ArtifactPromoteInput = Self::decode_params(&params_json)?;
        Ok(build_artifact_promote_frame(&req_id, &client_request_id, &input)?.into())
    }

    pub fn build_pin_frame(
        &self,
        req_id: String,
        client_request_id: String,
        params_json: String,
    ) -> Result<FfiArtifactWireFrame, FfiArtifactError> {
        let input: ArtifactPinInput = Self::decode_params(&params_json)?;
        Ok(build_artifact_set_pinned_frame(&req_id, &client_request_id, &input)?.into())
    }

    pub fn build_star_frame(
        &self,
        req_id: String,
        client_request_id: String,
        params_json: String,
    ) -> Result<FfiArtifactWireFrame, FfiArtifactError> {
        let input: ArtifactStarInput = Self::decode_params(&params_json)?;
        Ok(build_artifact_set_starred_frame(&req_id, &client_request_id, &input)?.into())
    }

    pub fn build_rename_frame(
        &self,
        req_id: String,
        client_request_id: String,
        params_json: String,
    ) -> Result<FfiArtifactWireFrame, FfiArtifactError> {
        let input: ArtifactRenameInput = Self::decode_params(&params_json)?;
        Ok(build_artifact_rename_frame(&req_id, &client_request_id, &input)?.into())
    }

    pub fn build_restore_frame(
        &self,
        environment_id: String,
        req_id: String,
        client_request_id: String,
        params_json: String,
    ) -> Result<FfiArtifactWireFrame, FfiArtifactError> {
        let input: ArtifactRestoreInput = Self::decode_params(&params_json)?;
        Ok(self
            .lock_store()?
            .build_checked_restore_frame(&environment_id, &req_id, &client_request_id, &input)?
            .into())
    }

    pub fn build_delete_frame(
        &self,
        environment_id: String,
        req_id: String,
        client_request_id: String,
        params_json: String,
    ) -> Result<FfiArtifactWireFrame, FfiArtifactError> {
        let input: ArtifactDeleteInput = Self::decode_params(&params_json)?;
        Ok(self
            .lock_store()?
            .build_checked_delete_frame(&environment_id, &req_id, &client_request_id, &input)?
            .into())
    }
}

#[cfg(test)]
mod tests {
    use std::panic::{AssertUnwindSafe, catch_unwind};

    use goat2_contracts::ClientFrame;

    use super::*;

    fn art_id(ch: char) -> String {
        format!("art_{}", ch.to_string().repeat(32))
    }

    fn artv_id(ch: char) -> String {
        format!("artv_{}", ch.to_string().repeat(32))
    }

    #[test]
    fn ffi_handle_live_invalidation_cache_and_conflict_flow() {
        let handle = ArtifactStoreHandle::new();
        let env = "env-mac-studio".to_owned();
        let aid = art_id('a');
        assert_eq!(handle.epoch_for_environment(env.clone()).expect("epoch"), 0);

        let list_json = serde_json::json!([{
            "artifactId": aid, "title": "Plan", "kind": "markdown",
            "latestVersion": 2, "latestVersionId": artv_id('2'),
            "pinnedCount": 1, "createdAtMs": 1000, "updatedAtMs": 2000
        }])
        .to_string();
        let list_env = handle
            .apply_list_snapshot_json(env.clone(), list_json, true, 2000)
            .expect("list snapshot");
        assert_eq!((list_env.schema_version, list_env.epoch), (1, 1));

        let conflict = handle
            .build_update_frame(
                env.clone(),
                "req-1".into(),
                "cr-1".into(),
                serde_json::json!({"artifactId": aid, "expectedVersion": 1, "text": "# stale"})
                    .to_string(),
            )
            .expect_err("expected conflict");
        assert_eq!(
            conflict,
            FfiArtifactError::VersionConflict {
                artifact_id: aid.clone(),
                expected_version: 1,
                actual_version: 2,
            }
        );

        let changed = handle
            .apply_artifact_changed_event(
                env.clone(),
                serde_json::json!({
                    "type": "artifact_updated", "subId": "artifacts",
                    "artifact": {
                        "artifactId": aid, "title": "Plan v3", "kind": "markdown",
                        "latestVersion": 3, "latestVersionId": artv_id('3'),
                        "pinnedCount": 1, "createdAtMs": 1000, "updatedAtMs": 3000
                    }
                })
                .to_string(),
                3000,
            )
            .expect("changed event");
        assert_eq!(changed.epoch, 2);

        assert!(
            handle
                .put_text(
                    env.clone(),
                    aid.clone(),
                    artv_id('3'),
                    "sha3".into(),
                    "line1\n한글테스트\nline3".into(),
                    3001,
                )
                .expect("put text")
        );
        let page_env = handle
            .slice_cached_text_envelope(
                env.clone(),
                aid.clone(),
                artv_id('3'),
                "sha3".into(),
                serde_json::json!({"startLine": 2, "startByte": 0, "endLine": 2, "maxBytes": 64})
                    .to_string(),
            )
            .expect("slice")
            .expect("cached hit");
        let page_val: serde_json::Value =
            serde_json::from_str(&page_env.payload_json).expect("json");
        assert_eq!(page_val["text"], "한글테스트");

        let pin_frame = handle
            .build_pin_frame(
                "req-pin".into(),
                "cr-pin".into(),
                serde_json::json!({"artifactId": aid, "version": 3, "pinned": true}).to_string(),
            )
            .expect("pin frame");
        let _: ClientFrame =
            serde_json::from_str(&pin_frame.payload_json).expect("valid ClientFrame");
        assert!(pin_frame.phone_allowed);

        let paged = handle
            .build_paged_read_rpc(
                "cr-read".into(),
                serde_json::json!({"artifactId": aid, "startLine": 1, "startByte": 0, "maxBytes": 4096})
                    .to_string(),
            )
            .expect("paged read");
        assert_eq!(paged.method, "artifact.read");
    }

    #[test]
    fn ffi_free_helpers_export_spec_and_wire_validator() {
        let defaults = artifact_default_cache_limits();
        assert_eq!(
            (defaults.max_details_per_env, defaults.max_texts_per_env),
            (32, 16)
        );

        let spec = artifact_resolve_export_spec("Q4 / Launch".into(), "chart_json".into());
        assert_eq!(
            (spec.filename.as_str(), spec.mime_type.as_str()),
            ("Q4_Launch.json", "application/json")
        );

        let ok = artifact_validate_wire_frame(
            serde_json::json!({"type": "artifact_list", "reqId": "r1", "clientRequestId": "c1", "limit": 25})
                .to_string(),
            true,
        )
        .expect("valid phone frame");
        assert!(ok.phone_allowed);
    }

    #[test]
    fn poisoned_handle_fails_closed() {
        let handle = ArtifactStoreHandle::new();
        let _ = catch_unwind(AssertUnwindSafe(|| {
            let _guard = handle.state.lock();
            panic!("intentional test poison");
        }));
        assert_eq!(
            handle.epoch_for_environment("env-1".into()),
            Err(FfiArtifactError::Poisoned)
        );
    }
}
