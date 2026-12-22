//! Pure data types, contract-pinned constants, and error surface for the `artifacts` domain.

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Schema version stamped on every compact JSON envelope emitted by `ArtifactStore`.
pub const ARTIFACT_ENVELOPE_SCHEMA_VERSION: i32 = 1;

/// Largest uncompressed UTF-8 text of one artifact version (`goat2-contracts::ARTIFACT_MAX_TEXT_BYTES`).
pub const ARTIFACT_MAX_TEXT_BYTES: usize = 1024 * 1024;
/// Maximum pinned versions per artifact (`goat2-contracts::ARTIFACT_MAX_PINNED_VERSIONS`).
pub const ARTIFACT_MAX_PINNED_VERSIONS: i32 = 25;
/// Maximum title length in Unicode scalar values after trimming (`goat2-contracts::ARTIFACT_MAX_TITLE_CHARS`).
pub const ARTIFACT_MAX_TITLE_CHARS: usize = 200;
/// Maximum `clientRequestId` byte length (`goat2-contracts::ARTIFACT_MAX_CLIENT_REQUEST_ID_LEN`).
pub const ARTIFACT_MAX_CLIENT_REQUEST_ID_LEN: usize = 128;
/// Maximum `reqId` / `subId` length (`client_frame_id` in `goat2-contracts`).
pub const ARTIFACT_MAX_FRAME_ID_LEN: usize = 256;
/// Host list page size cap (`goat2-host-store` / RN `ARTIFACT_LIST_PAGE`).
pub const ARTIFACT_LIST_PAGE_LIMIT: i32 = 100;
/// Maximum list pages read for a full environment scan (`2_000 / 100`).
pub const ARTIFACT_LIST_MAX_PAGES: i32 = 20;
/// Default `artifact.read` paged `maxBytes` (`goat2-host-ports::mcp::artifacts`).
pub const ARTIFACT_READ_DEFAULT_BYTES: i32 = 8_192;
/// Maximum `artifact.read` paged `maxBytes` (`goat2-host-ports::mcp::artifacts`).
pub const ARTIFACT_READ_MAX_BYTES: i32 = 32_768;

/// Offline cache limits matching RN `apps/mobile/src/features/artifacts/artifactsCache.ts`.
pub const ARTIFACT_CACHE_MAX_DETAILS: usize = 32;
pub const ARTIFACT_CACHE_MAX_TEXTS: usize = 16;
pub const ARTIFACT_CACHE_MAX_TEXT_BYTES: usize = 512 * 1024;
pub const ARTIFACT_CACHE_MAX_TOTAL_TEXT_BYTES: usize = 1024 * 1024;

/// Configurable per-environment cache bounds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactCacheLimits {
    pub max_details_per_env: i32,
    pub max_texts_per_env: i32,
    pub max_text_bytes: i64,
    pub max_total_text_bytes_per_env: i64,
}

impl Default for ArtifactCacheLimits {
    fn default() -> Self {
        Self {
            max_details_per_env: ARTIFACT_CACHE_MAX_DETAILS as i32,
            max_texts_per_env: ARTIFACT_CACHE_MAX_TEXTS as i32,
            max_text_bytes: ARTIFACT_CACHE_MAX_TEXT_BYTES as i64,
            max_total_text_bytes_per_env: ARTIFACT_CACHE_MAX_TOTAL_TEXT_BYTES as i64,
        }
    }
}

impl ArtifactCacheLimits {
    pub fn validate(&self) -> Result<(), ArtifactStoreError> {
        if self.max_details_per_env <= 0 {
            return Err(ArtifactStoreError::InvalidInput {
                field: "maxDetailsPerEnv",
                reason: "must be >= 1".to_owned(),
            });
        }
        if self.max_texts_per_env <= 0 {
            return Err(ArtifactStoreError::InvalidInput {
                field: "maxTextsPerEnv",
                reason: "must be >= 1".to_owned(),
            });
        }
        if self.max_text_bytes <= 0 || self.max_text_bytes as usize > ARTIFACT_MAX_TEXT_BYTES {
            return Err(ArtifactStoreError::InvalidInput {
                field: "maxTextBytes",
                reason: format!("must be between 1 and {ARTIFACT_MAX_TEXT_BYTES}"),
            });
        }
        if self.max_total_text_bytes_per_env < self.max_text_bytes {
            return Err(ArtifactStoreError::InvalidInput {
                field: "maxTotalTextBytesPerEnv",
                reason: "must be >= maxTextBytes".to_owned(),
            });
        }
        Ok(())
    }
}

/// Typed error surface for `artifacts` domain operations.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ArtifactStoreError {
    #[error("invalid artifact input `{field}`: {reason}")]
    InvalidInput { field: &'static str, reason: String },
    #[error("artifact `{artifact_id}` was not found in environment `{environment_id}`")]
    NotFound {
        environment_id: String,
        artifact_id: String,
    },
    #[error(
        "artifact `{artifact_id}` version conflict: expected v{expected_version}, cached latest is v{actual_version}"
    )]
    VersionConflict {
        artifact_id: String,
        expected_version: i32,
        actual_version: i32,
    },
    #[error("artifact payload exceeds limit ({bytes} > {max})")]
    CapacityExceeded { bytes: i64, max: i64 },
    #[error("artifact wire contract violation `{code}`: {reason}")]
    ContractViolation { code: String, reason: String },
    #[error("artifact cache storage failed: {reason}")]
    Persistence { reason: String },
}

/// Capabilities declared by an artifact (`goat2-contracts::ArtifactCapabilities`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactCapabilities {
    #[serde(default)]
    pub ai: bool,
    #[serde(default)]
    pub storage: bool,
    #[serde(default)]
    pub offline_snapshot: bool,
    #[serde(default)]
    pub share: bool,
}

/// Wire-compatible metadata for one durable artifact (`goat2-contracts::ArtifactRecord`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactRecord {
    pub artifact_id: String,
    pub title: String,
    pub kind: String,
    #[serde(default = "default_active_status")]
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<String>,
    pub latest_version: i32,
    pub latest_version_id: String,
    #[serde(default)]
    pub capabilities: ArtifactCapabilities,
    #[serde(default = "default_local_origin")]
    pub origin: String,
    #[serde(default)]
    pub starred: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version_count: Option<i32>,
    #[serde(default)]
    pub pinned_count: i32,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

fn default_active_status() -> String {
    "active".to_owned()
}

fn default_local_origin() -> String {
    "local".to_owned()
}

/// One immutable version of an artifact (`goat2-contracts::ArtifactVersionRecord`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactVersionRecord {
    pub artifact_id: String,
    pub version: i32,
    pub version_id: String,
    pub content_sha256: String,
    pub raw_bytes: i64,
    #[serde(default)]
    pub stored_bytes: i64,
    pub pinned: bool,
    pub change: String,
    pub created_at_ms: i64,
}

/// Metadata plus retained version history (newest first).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactDetail {
    pub artifact: ArtifactRecord,
    pub versions: Vec<ArtifactVersionRecord>,
}

/// Cached immutable text entry returned from the bounded cache.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactCachedText {
    pub artifact_id: String,
    pub version_id: String,
    pub content_sha256: String,
    pub text: String,
    pub utf8_bytes: i64,
    pub saved_at_ms: i64,
}

/// Provenance badge for displayed artifact data (cached text is never presented as live).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ArtifactSource {
    Live,
    Cached {
        #[serde(rename = "savedAtMs")]
        saved_at_ms: i64,
    },
    Unavailable,
}

/// Live `artifact_updated` / `artifact_changed` event pushed over `subscribe_artifacts`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactChangedEvent {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sub_id: Option<String>,
    pub artifact: ArtifactRecord,
    #[serde(default)]
    pub deleted: bool,
}

/// Result of applying a live change event or snapshot to `ArtifactStore`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactApplyOutcome {
    pub environment_id: String,
    pub artifact_id: String,
    pub epoch: i64,
    pub deleted: bool,
    pub detail_invalidated: bool,
    pub texts_evicted: i32,
}

/// Filter parameters for deterministic list projection.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactListFilter {
    #[serde(default)]
    pub search_query: String,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub thread_id: Option<String>,
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default)]
    pub starred_only: bool,
}

/// Pinned vs Recent list split matching RN `groupArtifacts`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactListGroups {
    pub pinned: Vec<ArtifactRecord>,
    pub recent: Vec<ArtifactRecord>,
}

/// Full deterministic list projection stamped with the environment's invalidation epoch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactListProjection {
    pub schema_version: i32,
    pub environment_id: String,
    pub epoch: i64,
    pub total_count: i32,
    pub pinned: Vec<ArtifactRecord>,
    pub recent: Vec<ArtifactRecord>,
    /// Flat ordered view: pinned first, then recent (each sorted by `updated_at_ms DESC`, title ASC).
    pub ordered: Vec<ArtifactRecord>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArtifactPinAction {
    Pin,
    Unpin,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArtifactPinDisableReason {
    Limit,
    Offline,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactPinToggle {
    pub action: ArtifactPinAction,
    pub disabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<ArtifactPinDisableReason>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArtifactViewerMode {
    SandboxedHtml,
    Chart,
    Markdown,
    Source,
}

impl ArtifactViewerMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::SandboxedHtml => "sandboxed_html",
            Self::Chart => "chart",
            Self::Markdown => "markdown",
            Self::Source => "source",
        }
    }
}

/// Turn-level artifact reference projected from an agent tool call (`turnArtifactCards.logic.ts`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnArtifactRef {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact_id: Option<String>,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_source_item_id: Option<String>,
}

/// Safe export descriptor (sanitized filename, extension, MIME type, viewer/language hints).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactExportDescriptor {
    pub filename: String,
    pub extension: String,
    pub mime_type: String,
    pub language: String,
    pub viewer_mode: ArtifactViewerMode,
}

/// Validated closed-schema outbound JSON frame or RPC payload ready for transport dispatch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactWireFrame {
    pub schema_version: i32,
    pub method: String,
    pub client_request_id: String,
    pub payload_json: String,
    pub phone_allowed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required_scope: Option<String>,
}
