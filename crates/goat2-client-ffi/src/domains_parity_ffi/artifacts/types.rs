//! UniFFI value types, error conversions, and free helpers for `ArtifactStoreHandle`.

use goat2_client_core::domains::artifacts::{
    ArtifactCacheLimits, ArtifactExportDescriptor, ArtifactStoreError, ArtifactWireFrame,
    resolve_export_descriptor, validate_artifact_wire_frame,
};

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
    #[error("artifact cache storage failed: {reason}")]
    Persistence { reason: String },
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
            ArtifactStoreError::Persistence { reason } => Self::Persistence { reason },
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
pub(super) struct SlicePageParams {
    #[serde(default)]
    pub(super) start_line: Option<i32>,
    #[serde(default)]
    pub(super) start_byte: Option<i32>,
    #[serde(default)]
    pub(super) end_line: Option<i32>,
    #[serde(default)]
    pub(super) max_bytes: Option<i32>,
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
