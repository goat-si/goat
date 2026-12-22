//! Clean-room contracts for first-class image and video generation, editing,
//! capability discovery, and compact timeline media references.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::serde_util::present_nonnull;

/// Maximum prompt length in characters for media generation calls.
pub const MEDIA_PROMPT_MAX_CHARS: usize = 8_192;
/// Maximum reference images accepted across supported models.
pub const MEDIA_MAX_REFERENCE_IMAGES: usize = 16;
/// Maximum interior video keyframes accepted on supported models.
pub const MEDIA_MAX_KEYFRAMES: usize = 4;
/// Maximum video duration in seconds accepted by supported BYOK APIs.
pub const MEDIA_MAX_VIDEO_DURATION_SECS: u32 = 15;
/// Maximum generated image blob size persisted into thread blobs (20 MiB).
pub const MEDIA_GENERATED_IMAGE_MAX_BYTES: usize = 20 * 1024 * 1024;
/// Maximum generated video blob size persisted into thread blobs (100 MiB).
pub const MEDIA_GENERATED_VIDEO_MAX_BYTES: usize = 100 * 1024 * 1024;

crate::open_enum! {
    /// Generated media artifact kind.
    pub enum MediaKind {
        Image => "image",
        Video => "video",
    }
}

crate::open_enum! {
    /// Media generation or editing operation.
    pub enum MediaOperation {
        GenerateImage => "generate_image",
        EditImage => "edit_image",
        GenerateVideo => "generate_video",
        EditVideo => "edit_video",
        ExtendVideo => "extend_video",
    }
}

crate::open_enum! {
    /// Execution route backing a media generation model.
    pub enum MediaRouteKind {
        Byok => "byok",
        ByosCli => "byos_cli",
    }
}

crate::open_enum! {
    /// Install and sign-in state of a subscription CLI route (`byos_cli`) on the host.
    pub enum MediaCliAuthState {
        /// The CLI program is not installed or not on the host's PATH.
        NotInstalled => "not_installed",
        /// The CLI is installed but has no signed-in account.
        NotSignedIn => "not_signed_in",
        /// The CLI is installed and signed in.
        SignedIn => "signed_in",
    }
}

crate::open_enum! {
    /// Caller-selectable provider route for media generation.
    pub enum MediaProviderChoice {
        Auto => "auto",
        OpenAi => "openai",
        Google => "google",
        Xai => "xai",
        CodexCli => "codex_cli",
        AntigravityCli => "antigravity_cli",
        GrokCli => "grok_cli",
        LocalCli => "local_cli",
    }
}

/// One timestamped interior keyframe anchor for video generation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MediaVideoKeyframe {
    /// Timestamp offset in seconds strictly inside `(0, duration_seconds)`.
    pub timestamp_seconds: f64,
    /// Workspace-relative or thread-scoped image path.
    pub image_path: String,
}

/// Input arguments for `media.generate_image`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MediaGenerateImageArgs {
    pub prompt: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub provider: Option<MediaProviderChoice>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reference_images: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub aspect_ratio: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub resolution: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub quality: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub transparent_background: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub output_format: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub output_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub client_request_id: Option<String>,
}

/// Input arguments for `media.edit_image`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MediaEditImageArgs {
    pub prompt: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub provider: Option<MediaProviderChoice>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reference_images: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub mask_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub aspect_ratio: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub resolution: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub quality: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub transparent_background: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub output_format: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub output_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub client_request_id: Option<String>,
}

/// Input arguments for `media.generate_video`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MediaGenerateVideoArgs {
    pub prompt: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub provider: Option<MediaProviderChoice>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub model: Option<String>,
    /// Optional first-frame image path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub image_path: Option<String>,
    /// Optional last-frame image path (equal to `image_path` for seamless loops).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub last_frame_path: Option<String>,
    /// Optional interior timestamped keyframes.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub keyframes: Vec<MediaVideoKeyframe>,
    /// Optional subject/style reference images.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reference_images: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub duration_seconds: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub aspect_ratio: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub resolution: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub audio: Option<bool>,
    /// Optional source video path for edit/extend on supported models.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub source_video_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub output_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub client_request_id: Option<String>,
}

/// Deterministic compact result envelope returned by `media.*` tools and HTTP endpoints.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MediaGenerationResult {
    pub job_id: String,
    pub kind: MediaKind,
    pub operation: MediaOperation,
    pub provider: String,
    pub model: String,
    /// Thread-scoped attachment id registered in `AssetService`.
    pub attachment_id: String,
    /// Relative blob path inside the thread folder (`blobs/...`).
    pub blob_path: String,
    /// Optional workspace or approved absolute path where the output was also saved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub saved_path: Option<String>,
    pub mime_type: String,
    #[ts(as = "u64")]
    pub size_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub height: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub duration_ms: Option<u32>,
    /// Lowercase SHA-256 hex digest of the persisted media artifact.
    pub sha256: String,
    pub prompt: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub revised_prompt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub aspect_ratio: Option<String>,
    pub reference_count: u32,
    pub keyframe_count: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub has_audio: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub transparent_background: Option<bool>,
    /// Output tier the request asked for or the model used (`1K`, `2K`, `720p`, or a pixel size).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub resolution: Option<String>,
    /// Rendering effort the request asked for (`low`, `medium`, `high`), when the model offers one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub quality: Option<String>,
    /// Output file format (`png`, `jpeg`, `webp`) the request asked for, when the model offers one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub output_format: Option<String>,
    /// Compact metadata payload mirrored for timeline card promotion.
    pub media_gen: CompactMediaGenRef,
    /// Media library item recorded for this output (absent when recording failed).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub library_item_id: Option<String>,
}

crate::open_enum! {
    /// Where a media library item was produced: the standalone Media Studio or a chat thread.
    pub enum MediaLibraryOrigin {
        Studio => "studio",
        Thread => "thread",
    }
}

/// One generated image or video recorded in the host's persistent media library.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MediaLibraryItem {
    /// Stable library id (`ml_<hex>`).
    pub id: String,
    pub kind: MediaKind,
    pub operation: MediaOperation,
    pub origin: MediaLibraryOrigin,
    pub provider: String,
    pub model: String,
    pub prompt: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub revised_prompt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub aspect_ratio: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub height: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub duration_ms: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub has_audio: Option<bool>,
    /// Output tier the item was generated at (`1K`, `2K`, `720p`, or a pixel size), when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub resolution: Option<String>,
    /// Rendering effort the item was generated with, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub quality: Option<String>,
    /// Output file format the request asked for, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub output_format: Option<String>,
    /// Set when a transparent background was requested: true when the output has alpha, false when
    /// it came back opaque. Absent when none was requested.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub transparent_background: Option<bool>,
    pub mime_type: String,
    #[ts(as = "u64")]
    pub size_bytes: u64,
    pub sha256: String,
    /// Unix time in milliseconds when the item was recorded.
    #[ts(as = "u64")]
    pub created_at_ms: u64,
    /// Kept by the person (the Saved filter); unsaved studio items may be pruned past the library cap.
    pub saved: bool,
    /// Thread that produced the item (`origin = thread`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub thread_id: Option<String>,
    /// Thread attachment id of the item's blob (`origin = thread`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub attachment_id: Option<String>,
    /// Library item an edit started from, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub source_item_id: Option<String>,
    /// Host path accepted as a reference, mask or first-frame input by the next request.
    pub input_path: String,
    /// Suggested download file name (`goat-image-20261211-073000.png`).
    pub file_name: String,
    /// Short-lived host-relative capability URL for the full file (minted per listing, never stored).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub url: Option<String>,
    /// Short-lived host-relative capability URL for a small preview (images only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub thumb_url: Option<String>,
    /// Unix time in milliseconds when `url` and `thumbUrl` stop working.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, as = "Option<u64>")]
    pub urls_expire_at_ms: Option<u64>,
}

/// One page of `GET /api/media-gen/library`, newest first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MediaLibraryPage {
    pub items: Vec<MediaLibraryItem>,
    /// Opaque cursor for the next (older) page; absent on the last page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub next_cursor: Option<String>,
    /// Items matching the filter across all pages.
    pub total: u32,
}

/// Body of `PATCH /api/media-gen/library/{id}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MediaLibraryUpdateArgs {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub saved: Option<bool>,
}

/// Result of `POST /api/media-gen/inputs`: an uploaded reference or mask image kept for requests.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MediaInputUploadResult {
    /// Host path accepted as a reference, mask or first-frame input.
    pub path: String,
    pub mime_type: String,
    #[ts(as = "u64")]
    pub size_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub height: Option<u32>,
}

/// One documented output pixel size of a model for an aspect ratio and, optionally, an output tier.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MediaOutputSize {
    pub aspect_ratio: String,
    /// Output tier this size belongs to (`1K`, `2K`); absent when the model has a single tier.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub resolution: Option<String>,
    pub width: u32,
    pub height: u32,
}

/// Per-model capability declaration returned by `GET /api/media-gen/capabilities`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MediaModelCapability {
    pub provider: String,
    pub model_id: String,
    pub display_name: String,
    pub kind: MediaKind,
    pub operations: Vec<MediaOperation>,
    pub configured: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub route_kind: Option<MediaRouteKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub route_detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub required_secret_name: Option<String>,
    pub max_reference_images: u8,
    pub supports_transparent_background: bool,
    pub supports_mask: bool,
    pub supports_svg: bool,
    pub supports_first_frame: bool,
    pub supports_last_frame: bool,
    pub max_keyframes: u8,
    pub supports_audio: bool,
    pub supports_video_edit: bool,
    pub supports_video_extend: bool,
    pub aspect_ratios: Vec<String>,
    /// Output tiers (`1K`, `2K`, `720p`) or documented pixel sizes; empty means no choice.
    pub resolutions: Vec<String>,
    pub durations_seconds: Vec<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub r2v_max_resolution: Option<String>,
    /// Output file formats the caller may pick (`png`, `jpeg`, `webp`). Absent or empty means
    /// the model offers no choice; older hosts omit the field.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub output_formats: Vec<String>,
    /// Rendering effort levels the caller may pick (`low`, `medium`, `high`). Absent or empty
    /// means the model offers no choice.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub qualities: Vec<String>,
    /// Pixel sizes per aspect ratio and output tier. Absent or empty when the route cannot name one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub output_sizes: Vec<MediaOutputSize>,
    /// True when `outputSizes` are targets the route asks for (for example in the prompt) and the
    /// result may miss them. Absent or false when they are sizes the provider API documents.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub output_sizes_approximate: bool,
}

/// Runtime circuit breaker state for a BYOK media provider.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MediaProviderCircuitState {
    Closed,
    Open,
    HalfOpen,
}

/// Operator-visible circuit breaker health for a BYOK media provider.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MediaProviderCircuitStatus {
    pub state: MediaProviderCircuitState,
    pub failure_count: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, as = "Option<u64>")]
    pub retry_after_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub last_error_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub last_error_summary: Option<String>,
}

/// Per-provider detection, Vault key presence, and user ON/OFF toggle state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MediaProviderStatus {
    pub provider: String,
    pub display_name: String,
    pub route_kind: MediaRouteKind,
    /// True when the CLI is signed in or the API key is configured.
    pub detected: bool,
    /// User-controlled Media Studio ON/OFF switch (defaults to true).
    pub enabled: bool,
    /// Effective readiness (`detected && enabled`).
    pub ready: bool,
    /// Allowlisted vault secret name for BYOK API key providers (absent for BYOS CLIs).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub secret_name: Option<String>,
    /// True when a key is persisted in the host secrets vault (enables Delete action; never exposes plaintext).
    #[serde(default)]
    pub has_stored_key: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub route_detail: Option<String>,
    /// Live circuit breaker state for BYOK providers when unhealthy, cooling down, or probing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub circuit: Option<MediaProviderCircuitStatus>,
    /// Install and sign-in state for subscription CLI providers (absent for BYOK providers and
    /// from hosts older than this field, where `detected` alone tells signed in or not).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub cli_auth: Option<MediaCliAuthState>,
}

/// Body of `PATCH /api/media-gen/providers/{provider}` toggling a provider ON or OFF.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MediaProviderPreferenceArgs {
    pub enabled: bool,
}

/// Capability discovery response for Web and Mobile media-gen controls.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MediaCapabilitiesResponse {
    pub models: Vec<MediaModelCapability>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub providers: Vec<MediaProviderStatus>,
}

/// Input payload for saving a generated thread media blob to a workspace path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MediaSaveOutputArgs {
    pub thread_id: String,
    pub attachment_id: String,
    pub output_path: String,
}

/// Result returned after saving a generated thread media blob to disk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MediaSaveOutputResult {
    pub saved_path: String,
    #[ts(as = "u64")]
    pub size_bytes: u64,
    pub sha256: String,
}

/// Compact media generation reference preserved inside `CompactToolOutput.media_gen`
/// (bounded well within `COMPACT_TOOL_OUTPUT_MAX_BYTES = 8192`) so Web and Mobile timeline
/// cards survive log replay without storing raw base64 payloads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CompactMediaGenRef {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub job_id: Option<String>,
    pub kind: MediaKind,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "MediaOperation")]
    pub operation: Option<MediaOperation>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub provider: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub model: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub attachment_id: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub saved_path: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub mime_type: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nonnull"
    )]
    #[ts(optional, type = "number")]
    #[schemars(with = "f64")]
    pub width: Option<serde_json::Number>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nonnull"
    )]
    #[ts(optional, type = "number")]
    #[schemars(with = "f64")]
    pub height: Option<serde_json::Number>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nonnull"
    )]
    #[ts(optional, type = "number")]
    #[schemars(with = "f64")]
    pub duration_ms: Option<serde_json::Number>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub sha256: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub prompt: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub revised_prompt: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub aspect_ratio: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nonnull"
    )]
    #[ts(optional, type = "number")]
    #[schemars(with = "f64")]
    pub reference_count: Option<serde_json::Number>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nonnull"
    )]
    #[ts(optional, type = "number")]
    #[schemars(with = "f64")]
    pub keyframe_count: Option<serde_json::Number>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub status: Option<String>,
    #[serde(flatten)]
    #[ts(skip)]
    pub extra: BTreeMap<String, serde_json::Value>,
}
