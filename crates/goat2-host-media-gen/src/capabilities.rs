//! Declarative per-model capability profiles for official BYOK media APIs.
//!
//! Single source of truth consumed by:
//! - offline 0ms validation (`validate.rs`),
//! - provider selection (`service.rs`), and
//! - `GET /api/media-gen/capabilities` (Web & Mobile UI controls).

use goat2_contracts::{
    MediaCapabilitiesResponse, MediaKind, MediaModelCapability, MediaOperation, MediaRouteKind,
};

/// Hardcoded allowlist of vault secret names permitted for official BYOK media generation.
/// Caller input may NEVER name arbitrary secrets.
pub const SECRET_OPENAI_API_KEY: &str = "OPENAI_API_KEY";
pub const SECRET_GEMINI_API_KEY: &str = "GEMINI_API_KEY";
pub const SECRET_XAI_API_KEY: &str = "XAI_API_KEY";
pub const SECRET_VERTEX_ACCESS_TOKEN: &str = "VERTEX_AI_ACCESS_TOKEN";
pub const SECRET_VERTEX_PROJECT: &str = "VERTEX_AI_PROJECT";
pub const SECRET_VERTEX_LOCATION: &str = "VERTEX_AI_LOCATION";

/// Static model specification used for offline validation and capability discovery.
#[derive(Debug, Clone, Copy)]
pub struct ModelProfile {
    pub provider: &'static str,
    pub model_id: &'static str,
    pub display_name: &'static str,
    pub kind: MediaKindSpec,
    pub supports_edit: bool,
    pub supports_extend: bool,
    pub required_secret: &'static str,
    pub max_reference_images: u8,
    pub supports_transparent_background: bool,
    pub supports_mask: bool,
    pub needs_local_mask_composite: bool,
    pub supports_svg: bool,
    pub supports_first_frame: bool,
    pub supports_last_frame: bool,
    pub max_keyframes: u8,
    pub keyframe_grid_thirds: bool,
    pub supports_audio: bool,
    pub aspect_ratios: &'static [&'static str],
    pub resolutions: &'static [&'static str],
    pub durations_seconds: &'static [u32],
    pub max_two_frame_duration_seconds: Option<u32>,
    pub r2v_max_resolution: Option<&'static str>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaKindSpec {
    Image,
    Video,
}

const IMAGE_RATIOS_STD: &[&str] = &["1:1", "4:3", "3:4", "16:9", "9:16", "3:2", "2:3"];
const IMAGE_RATIOS_WIDE: &[&str] = &["1:1", "4:3", "3:4", "16:9", "9:16", "3:2", "2:3", "21:9"];
const VIDEO_RATIOS_STD: &[&str] = &["16:9", "9:16", "1:1", "4:3", "3:4"];
const VIDEO_RATIOS_GOOGLE: &[&str] = &["16:9", "9:16"];

const OPENAI_IMAGE_RES: &[&str] = &["auto", "1024x1024", "1536x1024", "1024x1536"];
const GOOGLE_IMAGE_RES: &[&str] = &["1K", "2K", "4K", "8K"];
const XAI_IMAGE_RES: &[&str] = &["1k", "1.5k", "2k"];
const XAI_VIDEO_RES: &[&str] = &["480p", "720p", "1080p"];
const GOOGLE_VIDEO_RES: &[&str] = &["360p", "720p", "1080p", "4k"];
const VEO_VIDEO_RES: &[&str] = &["720p", "1080p", "4k"];

const XAI_VIDEO_DURATIONS: &[u32] = &[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15];
const GOOGLE_OMNI_DURATIONS: &[u32] = &[3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15];
const VEO_DURATIONS: &[u32] = &[4, 6, 8];

/// Canonical registry of official BYOK media generation models (Dec 2026 verified).
/// OpenAI video (`sora-*` / `/v1/videos`) is permanently sunset and intentionally omitted.
pub const MODEL_PROFILES: &[ModelProfile] = &[
    ModelProfile {
        provider: "google",
        model_id: "gemini-nano-banana-3",
        display_name: "Gemini Nano Banana 3",
        kind: MediaKindSpec::Image,
        supports_edit: true,
        supports_extend: false,
        required_secret: SECRET_GEMINI_API_KEY,
        max_reference_images: 14,
        supports_transparent_background: true,
        supports_mask: true,
        needs_local_mask_composite: false,
        supports_svg: false,
        supports_first_frame: false,
        supports_last_frame: false,
        max_keyframes: 0,
        keyframe_grid_thirds: false,
        supports_audio: false,
        aspect_ratios: IMAGE_RATIOS_WIDE,
        resolutions: GOOGLE_IMAGE_RES,
        durations_seconds: &[],
        max_two_frame_duration_seconds: None,
        r2v_max_resolution: None,
    },
    ModelProfile {
        provider: "openai",
        model_id: "gpt-image-2.6-sunburst",
        display_name: "GPT Image 2.6 Sunburst",
        kind: MediaKindSpec::Image,
        supports_edit: true,
        supports_extend: false,
        required_secret: SECRET_OPENAI_API_KEY,
        max_reference_images: 16,
        supports_transparent_background: true,
        supports_mask: true,
        needs_local_mask_composite: true,
        supports_svg: false,
        supports_first_frame: false,
        supports_last_frame: false,
        max_keyframes: 0,
        keyframe_grid_thirds: false,
        supports_audio: false,
        aspect_ratios: IMAGE_RATIOS_STD,
        resolutions: OPENAI_IMAGE_RES,
        durations_seconds: &[],
        max_two_frame_duration_seconds: None,
        r2v_max_resolution: None,
    },
    ModelProfile {
        provider: "openai",
        model_id: "gpt-image-2.6-flare",
        display_name: "GPT Image 2.6 Flare",
        kind: MediaKindSpec::Image,
        supports_edit: true,
        supports_extend: false,
        required_secret: SECRET_OPENAI_API_KEY,
        max_reference_images: 16,
        supports_transparent_background: true,
        supports_mask: true,
        needs_local_mask_composite: true,
        supports_svg: false,
        supports_first_frame: false,
        supports_last_frame: false,
        max_keyframes: 0,
        keyframe_grid_thirds: false,
        supports_audio: false,
        aspect_ratios: IMAGE_RATIOS_STD,
        resolutions: OPENAI_IMAGE_RES,
        durations_seconds: &[],
        max_two_frame_duration_seconds: None,
        r2v_max_resolution: None,
    },
    ModelProfile {
        provider: "xai",
        model_id: "grok-imagine-image-2.0",
        display_name: "Grok Imagine Image 2.0",
        kind: MediaKindSpec::Image,
        supports_edit: true,
        supports_extend: false,
        required_secret: SECRET_XAI_API_KEY,
        max_reference_images: 5,
        supports_transparent_background: false,
        supports_mask: false,
        needs_local_mask_composite: false,
        supports_svg: false,
        supports_first_frame: false,
        supports_last_frame: false,
        max_keyframes: 0,
        keyframe_grid_thirds: false,
        supports_audio: false,
        aspect_ratios: IMAGE_RATIOS_STD,
        resolutions: XAI_IMAGE_RES,
        durations_seconds: &[],
        max_two_frame_duration_seconds: None,
        r2v_max_resolution: None,
    },
    ModelProfile {
        provider: "xai",
        model_id: "grok-imagine-image",
        display_name: "Grok Imagine Image",
        kind: MediaKindSpec::Image,
        supports_edit: true,
        supports_extend: false,
        required_secret: SECRET_XAI_API_KEY,
        max_reference_images: 5,
        supports_transparent_background: false,
        supports_mask: false,
        needs_local_mask_composite: false,
        supports_svg: false,
        supports_first_frame: false,
        supports_last_frame: false,
        max_keyframes: 0,
        keyframe_grid_thirds: false,
        supports_audio: false,
        aspect_ratios: IMAGE_RATIOS_STD,
        resolutions: XAI_IMAGE_RES,
        durations_seconds: &[],
        max_two_frame_duration_seconds: None,
        r2v_max_resolution: None,
    },
    ModelProfile {
        provider: "xai",
        model_id: "grok-imagine-video-1.5",
        display_name: "Grok Imagine Video 1.5",
        kind: MediaKindSpec::Video,
        supports_edit: true,
        supports_extend: true,
        required_secret: SECRET_XAI_API_KEY,
        max_reference_images: 14,
        supports_transparent_background: false,
        supports_mask: false,
        needs_local_mask_composite: false,
        supports_svg: false,
        supports_first_frame: true,
        supports_last_frame: true,
        max_keyframes: 4,
        keyframe_grid_thirds: true,
        supports_audio: true,
        aspect_ratios: VIDEO_RATIOS_STD,
        resolutions: XAI_VIDEO_RES,
        durations_seconds: XAI_VIDEO_DURATIONS,
        max_two_frame_duration_seconds: None,
        r2v_max_resolution: Some("720p"),
    },
    ModelProfile {
        provider: "xai",
        model_id: "grok-imagine-video-1.5-lite",
        display_name: "Grok Imagine Video 1.5 Lite",
        kind: MediaKindSpec::Video,
        supports_edit: false,
        supports_extend: true,
        required_secret: SECRET_XAI_API_KEY,
        max_reference_images: 14,
        supports_transparent_background: false,
        supports_mask: false,
        needs_local_mask_composite: false,
        supports_svg: false,
        supports_first_frame: true,
        supports_last_frame: true,
        max_keyframes: 4,
        keyframe_grid_thirds: true,
        supports_audio: true,
        aspect_ratios: VIDEO_RATIOS_STD,
        resolutions: XAI_VIDEO_RES,
        durations_seconds: XAI_VIDEO_DURATIONS,
        max_two_frame_duration_seconds: None,
        r2v_max_resolution: Some("720p"),
    },
    ModelProfile {
        provider: "xai",
        model_id: "grok-imagine-video",
        display_name: "Grok Imagine Video",
        kind: MediaKindSpec::Video,
        supports_edit: true,
        supports_extend: true,
        required_secret: SECRET_XAI_API_KEY,
        max_reference_images: 7,
        supports_transparent_background: false,
        supports_mask: false,
        needs_local_mask_composite: false,
        supports_svg: false,
        supports_first_frame: true,
        supports_last_frame: true,
        max_keyframes: 4,
        keyframe_grid_thirds: true,
        supports_audio: true,
        aspect_ratios: VIDEO_RATIOS_STD,
        resolutions: XAI_VIDEO_RES,
        durations_seconds: XAI_VIDEO_DURATIONS,
        max_two_frame_duration_seconds: None,
        r2v_max_resolution: Some("720p"),
    },
    ModelProfile {
        provider: "google",
        model_id: "gemini-omni-1.2-flash",
        display_name: "Gemini Omni 1.2 Flash",
        kind: MediaKindSpec::Video,
        supports_edit: true,
        supports_extend: true,
        required_secret: SECRET_GEMINI_API_KEY,
        max_reference_images: 6,
        supports_transparent_background: false,
        supports_mask: false,
        needs_local_mask_composite: false,
        supports_svg: false,
        supports_first_frame: true,
        supports_last_frame: true,
        max_keyframes: 0,
        keyframe_grid_thirds: false,
        supports_audio: true,
        aspect_ratios: VIDEO_RATIOS_GOOGLE,
        resolutions: GOOGLE_VIDEO_RES,
        durations_seconds: GOOGLE_OMNI_DURATIONS,
        max_two_frame_duration_seconds: Some(10),
        r2v_max_resolution: None,
    },
    ModelProfile {
        provider: "google",
        model_id: "veo-3.1-generate-001",
        display_name: "Vertex AI Veo 3.1",
        kind: MediaKindSpec::Video,
        supports_edit: false,
        supports_extend: true,
        required_secret: SECRET_VERTEX_ACCESS_TOKEN,
        max_reference_images: 3,
        supports_transparent_background: false,
        supports_mask: false,
        needs_local_mask_composite: false,
        supports_svg: false,
        supports_first_frame: true,
        supports_last_frame: true,
        max_keyframes: 0,
        keyframe_grid_thirds: false,
        supports_audio: true,
        aspect_ratios: VIDEO_RATIOS_GOOGLE,
        resolutions: VEO_VIDEO_RES,
        durations_seconds: VEO_DURATIONS,
        max_two_frame_duration_seconds: None,
        r2v_max_resolution: None,
    },
    ModelProfile {
        provider: "google",
        model_id: "veo-3.1-fast-generate-001",
        display_name: "Vertex AI Veo 3.1 Fast",
        kind: MediaKindSpec::Video,
        supports_edit: false,
        supports_extend: true,
        required_secret: SECRET_VERTEX_ACCESS_TOKEN,
        max_reference_images: 3,
        supports_transparent_background: false,
        supports_mask: false,
        needs_local_mask_composite: false,
        supports_svg: false,
        supports_first_frame: true,
        supports_last_frame: true,
        max_keyframes: 0,
        keyframe_grid_thirds: false,
        supports_audio: true,
        aspect_ratios: VIDEO_RATIOS_GOOGLE,
        resolutions: VEO_VIDEO_RES,
        durations_seconds: VEO_DURATIONS,
        max_two_frame_duration_seconds: None,
        r2v_max_resolution: None,
    },
];

/// Look up a model profile by exact model id (case-insensitive).
pub fn find_model(model_id: &str) -> Option<&'static ModelProfile> {
    let target = model_id.trim();
    MODEL_PROFILES
        .iter()
        .find(|p| p.model_id.eq_ignore_ascii_case(target))
}

/// Default model for a provider + kind when the caller omitted `model`.
pub fn default_model_for(provider: &str, kind: MediaKindSpec) -> Option<&'static ModelProfile> {
    MODEL_PROFILES
        .iter()
        .find(|p| p.provider.eq_ignore_ascii_case(provider) && p.kind == kind)
}

/// Convert a static model profile into the wire contract capability record.
pub fn to_wire_capability(profile: &ModelProfile, configured: bool) -> MediaModelCapability {
    let (kind, mut operations) = match profile.kind {
        MediaKindSpec::Image => (MediaKind::Image, vec![MediaOperation::GenerateImage]),
        MediaKindSpec::Video => (MediaKind::Video, vec![MediaOperation::GenerateVideo]),
    };
    if profile.supports_edit {
        operations.push(match profile.kind {
            MediaKindSpec::Image => MediaOperation::EditImage,
            MediaKindSpec::Video => MediaOperation::EditVideo,
        });
    }
    if profile.supports_extend && profile.kind == MediaKindSpec::Video {
        operations.push(MediaOperation::ExtendVideo);
    }
    MediaModelCapability {
        provider: profile.provider.to_owned(),
        model_id: profile.model_id.to_owned(),
        display_name: profile.display_name.to_owned(),
        kind,
        operations,
        configured,
        route_kind: Some(MediaRouteKind::Byok),
        route_detail: Some(profile.required_secret.to_owned()),
        required_secret_name: Some(profile.required_secret.to_owned()),
        max_reference_images: profile.max_reference_images,
        supports_transparent_background: profile.supports_transparent_background,
        supports_mask: profile.supports_mask,
        supports_svg: profile.supports_svg,
        supports_first_frame: profile.supports_first_frame,
        supports_last_frame: profile.supports_last_frame,
        max_keyframes: profile.max_keyframes,
        supports_audio: profile.supports_audio,
        supports_video_edit: profile.supports_edit && profile.kind == MediaKindSpec::Video,
        supports_video_extend: profile.supports_extend && profile.kind == MediaKindSpec::Video,
        aspect_ratios: profile
            .aspect_ratios
            .iter()
            .map(|s| (*s).to_owned())
            .collect(),
        resolutions: profile
            .resolutions
            .iter()
            .map(|s| (*s).to_owned())
            .collect(),
        durations_seconds: profile.durations_seconds.to_vec(),
        r2v_max_resolution: profile.r2v_max_resolution.map(str::to_owned),
        output_formats: Vec::new(),
        qualities: Vec::new(),
        output_sizes: Vec::new(),
        output_sizes_approximate: false,
    }
}

/// Build the full capabilities list given a secret-availability predicate.
pub fn build_capabilities(has_secret: impl Fn(&str) -> bool) -> MediaCapabilitiesResponse {
    let models = MODEL_PROFILES
        .iter()
        .map(|profile| {
            let configured = if profile.required_secret == SECRET_VERTEX_ACCESS_TOKEN {
                has_secret(SECRET_VERTEX_ACCESS_TOKEN) && has_secret(SECRET_VERTEX_PROJECT)
            } else {
                has_secret(profile.required_secret)
            };
            to_wire_capability(profile, configured)
        })
        .collect();
    MediaCapabilitiesResponse {
        models,
        providers: Vec::new(),
    }
}
