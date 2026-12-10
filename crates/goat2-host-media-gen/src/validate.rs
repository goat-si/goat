//! Zero-latency offline validation for image and video generation parameters.
//!
//! Enforces model-level capability rules, sunset notices, parameter conflict guards,
//! reference limits, keyframe grid spacing, and pre-billing `output_path` checks before
//! any paid vendor HTTP call is issued.

use std::collections::HashSet;
use std::path::PathBuf;

use goat2_contracts::{
    MEDIA_PROMPT_MAX_CHARS, MediaEditImageArgs, MediaGenerateImageArgs, MediaGenerateVideoArgs,
    MediaProviderChoice,
};

use crate::capabilities::{MediaKindSpec, ModelProfile, default_model_for, find_model};
use crate::error::MediaGenError;
use crate::save_path::{SavePathPolicy, validate_output_path};

/// Validated image request ready for execution.
#[derive(Debug, Clone)]
pub struct ValidatedImageRequest {
    pub profile: &'static ModelProfile,
    pub is_edit: bool,
    pub prompt: String,
    pub reference_images: Vec<String>,
    pub mask_path: Option<String>,
    pub aspect_ratio: Option<String>,
    pub resolution: Option<String>,
    pub transparent_background: bool,
    pub output_format: String,
    pub output_path: Option<PathBuf>,
}

/// Validated video request ready for execution.
#[derive(Debug, Clone)]
pub struct ValidatedVideoRequest {
    pub profile: &'static ModelProfile,
    pub prompt: String,
    pub image_path: Option<String>,
    pub last_frame_path: Option<String>,
    pub keyframes: Vec<(f64, String)>,
    pub reference_images: Vec<String>,
    pub duration_seconds: u32,
    pub aspect_ratio: Option<String>,
    pub resolution: Option<String>,
    pub audio: Option<bool>,
    pub source_video_path: Option<String>,
    pub output_path: Option<PathBuf>,
}

fn validate_prompt(raw: &str) -> Result<String, MediaGenError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(MediaGenError::InvalidRequest(
            "Prompt cannot be empty.".into(),
        ));
    }
    if trimmed.chars().count() > MEDIA_PROMPT_MAX_CHARS {
        return Err(MediaGenError::InvalidRequest(format!(
            "Prompt exceeds maximum length of {MEDIA_PROMPT_MAX_CHARS} characters."
        )));
    }
    Ok(trimmed.to_owned())
}

fn resolve_profile(
    provider: Option<&MediaProviderChoice>,
    model: Option<&str>,
    kind: MediaKindSpec,
    has_secret: impl Fn(&str) -> bool,
) -> Result<&'static ModelProfile, MediaGenError> {
    if let Some(MediaProviderChoice::LocalCli) = provider {
        return Err(MediaGenError::UnsupportedCapability(
            "provider='local_cli' runs through native CLI tool passthrough, not direct BYOK API calls. Choose 'auto', 'google', 'openai', or 'xai'.".into(),
        ));
    }

    if kind == MediaKindSpec::Video
        && (matches!(provider, Some(MediaProviderChoice::OpenAi))
            || model.is_some_and(|m| m.to_ascii_lowercase().starts_with("sora")))
    {
        return Err(MediaGenError::DeprecatedOrShutdown(
            "OpenAI video generation (Sora / v1/videos) is permanently sunset. Use xAI (grok-imagine-video-1.5) or Google (gemini-omni-1.2-flash / veo-3.1-generate-001).".into(),
        ));
    }

    if let Some(model_id) = model.map(str::trim).filter(|m| !m.is_empty()) {
        let profile = find_model(model_id).ok_or_else(|| {
            MediaGenError::UnsupportedCapability(format!(
                "Unknown or unsupported media model '{model_id}'."
            ))
        })?;
        if profile.kind != kind {
            return Err(MediaGenError::ParamConflict(format!(
                "Model '{}' does not support {} generation.",
                profile.model_id,
                match kind {
                    MediaKindSpec::Image => "image",
                    MediaKindSpec::Video => "video",
                }
            )));
        }
        if let Some(p) = provider
            && *p != MediaProviderChoice::Auto
            && !profile.provider.eq_ignore_ascii_case(p.as_str())
        {
            return Err(MediaGenError::ParamConflict(format!(
                "Model '{}' belongs to provider '{}', not '{}'.",
                profile.model_id,
                profile.provider,
                p.as_str()
            )));
        }
        return Ok(profile);
    }

    match provider {
        Some(MediaProviderChoice::OpenAi) => default_model_for("openai", kind).ok_or_else(|| {
            MediaGenError::UnsupportedCapability("OpenAI does not support this media kind.".into())
        }),
        Some(MediaProviderChoice::Google) => default_model_for("google", kind).ok_or_else(|| {
            MediaGenError::UnsupportedCapability("Google does not support this media kind.".into())
        }),
        Some(MediaProviderChoice::Xai) => default_model_for("xai", kind).ok_or_else(|| {
            MediaGenError::UnsupportedCapability("xAI does not support this media kind.".into())
        }),
        Some(MediaProviderChoice::Unknown(other)) => Err(MediaGenError::UnsupportedCapability(
            format!("Unsupported media provider '{other}'."),
        )),
        None | Some(MediaProviderChoice::Auto) => {
            // Direct-first selection: pick the first configured official provider for this kind.
            let order: &[&str] = match kind {
                MediaKindSpec::Image => &["google", "openai", "xai"],
                MediaKindSpec::Video => &["xai", "google"],
            };
            for prov in order {
                if let Some(profile) = default_model_for(prov, kind)
                    && has_secret(profile.required_secret)
                {
                    return Ok(profile);
                }
            }
            let first = order
                .first()
                .and_then(|p| default_model_for(p, kind))
                .ok_or_else(|| {
                    MediaGenError::AuthMissing("No media provider configured.".into())
                })?;
            Err(MediaGenError::AuthMissing(format!(
                "No configured BYOK media API key found. Add {} (or another supported key) in Settings > Secrets.",
                first.required_secret
            )))
        }
        Some(MediaProviderChoice::LocalCli) => unreachable!(),
    }
}

pub fn validate_generate_image(
    args: &MediaGenerateImageArgs,
    policy: &SavePathPolicy,
    has_secret: impl Fn(&str) -> bool,
) -> Result<ValidatedImageRequest, MediaGenError> {
    let prompt = validate_prompt(&args.prompt)?;
    let profile = resolve_profile(
        args.provider.as_ref(),
        args.model.as_deref(),
        MediaKindSpec::Image,
        has_secret,
    )?;
    validate_image_common(
        profile,
        !args.reference_images.is_empty(),
        prompt,
        &args.reference_images,
        None,
        args.aspect_ratio.as_deref(),
        args.resolution.as_deref(),
        args.transparent_background.unwrap_or(false),
        args.output_format.as_deref(),
        args.output_path.as_deref(),
        policy,
    )
}

pub fn validate_edit_image(
    args: &MediaEditImageArgs,
    policy: &SavePathPolicy,
    has_secret: impl Fn(&str) -> bool,
) -> Result<ValidatedImageRequest, MediaGenError> {
    let prompt = validate_prompt(&args.prompt)?;
    if args.reference_images.is_empty() {
        return Err(MediaGenError::InvalidRequest(
            "media.edit_image requires at least one image in referenceImages.".into(),
        ));
    }
    let profile = resolve_profile(
        args.provider.as_ref(),
        args.model.as_deref(),
        MediaKindSpec::Image,
        has_secret,
    )?;
    validate_image_common(
        profile,
        true,
        prompt,
        &args.reference_images,
        args.mask_path.as_deref(),
        args.aspect_ratio.as_deref(),
        args.resolution.as_deref(),
        args.transparent_background.unwrap_or(false),
        args.output_format.as_deref(),
        args.output_path.as_deref(),
        policy,
    )
}

// discipline-allow: suppression-reason shared image/edit validation helper checks each validated request field explicitly
#[allow(clippy::too_many_arguments)]
fn validate_image_common(
    profile: &'static ModelProfile,
    is_edit: bool,
    prompt: String,
    reference_images: &[String],
    mask_path: Option<&str>,
    aspect_ratio: Option<&str>,
    resolution: Option<&str>,
    transparent_background: bool,
    output_format: Option<&str>,
    output_path: Option<&str>,
    policy: &SavePathPolicy,
) -> Result<ValidatedImageRequest, MediaGenError> {
    if reference_images.len() > usize::from(profile.max_reference_images) {
        return Err(MediaGenError::InvalidRequest(format!(
            "Model '{}' accepts at most {} reference images (got {}).",
            profile.model_id,
            profile.max_reference_images,
            reference_images.len()
        )));
    }
    let mask = mask_path
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .map(str::to_owned);
    if mask.is_some() && !profile.supports_mask {
        return Err(MediaGenError::UnsupportedCapability(format!(
            "Model '{}' does not support mask inpainting. Use gemini-nano-banana-3 or gpt-image-2.6-sunburst.",
            profile.model_id
        )));
    }
    let format = output_format
        .map(|f| f.trim().to_ascii_lowercase())
        .filter(|f| !f.is_empty())
        .unwrap_or_else(|| "png".to_owned());
    if !matches!(format.as_str(), "png" | "webp" | "jpeg" | "jpg") {
        return Err(MediaGenError::InvalidRequest(format!(
            "Unsupported output_format '{format}'. Expected png, webp, or jpeg."
        )));
    }
    if transparent_background {
        if !profile.supports_transparent_background {
            return Err(MediaGenError::UnsupportedCapability(format!(
                "Model '{}' does not support transparentBackground. Use gemini-nano-banana-3 or gpt-image-2.6-sunburst.",
                profile.model_id
            )));
        }
        if matches!(format.as_str(), "jpeg" | "jpg") {
            return Err(MediaGenError::ParamConflict(
                "transparentBackground=true conflicts with JPEG output; use png or webp.".into(),
            ));
        }
    }
    if let Some(ar) = aspect_ratio.map(str::trim).filter(|s| !s.is_empty())
        && !profile
            .aspect_ratios
            .iter()
            .any(|allowed| allowed.eq_ignore_ascii_case(ar))
    {
        return Err(MediaGenError::InvalidRequest(format!(
            "Aspect ratio '{ar}' is not supported by '{}'. Allowed: {}.",
            profile.model_id,
            profile.aspect_ratios.join(", ")
        )));
    }
    if let Some(res) = resolution.map(str::trim).filter(|s| !s.is_empty())
        && !profile
            .resolutions
            .iter()
            .any(|allowed| allowed.eq_ignore_ascii_case(res))
    {
        return Err(MediaGenError::InvalidRequest(format!(
            "Resolution '{res}' is not supported by '{}'. Allowed: {}.",
            profile.model_id,
            profile.resolutions.join(", ")
        )));
    }
    let resolved_output = match output_path.map(str::trim).filter(|p| !p.is_empty()) {
        Some(p) => Some(validate_output_path(p, policy)?),
        None => None,
    };

    Ok(ValidatedImageRequest {
        profile,
        is_edit,
        prompt,
        reference_images: reference_images.to_vec(),
        mask_path: mask,
        aspect_ratio: aspect_ratio
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty()),
        resolution: resolution
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty()),
        transparent_background,
        output_format: if format == "jpg" {
            "jpeg".to_owned()
        } else {
            format
        },
        output_path: resolved_output,
    })
}

pub fn validate_generate_video(
    args: &MediaGenerateVideoArgs,
    policy: &SavePathPolicy,
    has_secret: impl Fn(&str) -> bool,
) -> Result<ValidatedVideoRequest, MediaGenError> {
    let prompt = validate_prompt(&args.prompt)?;
    let profile = resolve_profile(
        args.provider.as_ref(),
        args.model.as_deref(),
        MediaKindSpec::Video,
        has_secret,
    )?;

    let duration = args.duration_seconds.unwrap_or_else(|| {
        if profile.durations_seconds.contains(&8) {
            8
        } else {
            profile.durations_seconds.first().copied().unwrap_or(6)
        }
    });
    if !profile.durations_seconds.contains(&duration) {
        return Err(MediaGenError::InvalidRequest(format!(
            "Duration {duration}s is not supported by '{}'.",
            profile.model_id
        )));
    }

    let first_frame = args
        .image_path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let last_frame = args
        .last_frame_path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let source_video = args
        .source_video_path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    if first_frame.is_some() && !profile.supports_first_frame {
        return Err(MediaGenError::UnsupportedCapability(format!(
            "Model '{}' does not support image_path (first frame).",
            profile.model_id
        )));
    }
    if last_frame.is_some() && !profile.supports_last_frame {
        return Err(MediaGenError::UnsupportedCapability(format!(
            "Model '{}' does not support last_frame_path.",
            profile.model_id
        )));
    }
    if first_frame.is_some()
        && last_frame.is_some()
        && let Some(max_two) = profile.max_two_frame_duration_seconds
        && duration > max_two
    {
        return Err(MediaGenError::ParamConflict(format!(
            "Model '{}' caps first+last frame interpolation at {max_two}s (requested {duration}s).",
            profile.model_id
        )));
    }

    if args.reference_images.len() > usize::from(profile.max_reference_images) {
        return Err(MediaGenError::InvalidRequest(format!(
            "Model '{}' accepts at most {} reference images (got {}).",
            profile.model_id,
            profile.max_reference_images,
            args.reference_images.len()
        )));
    }

    let resolution = args
        .resolution
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    if let Some(res) = &resolution {
        if !profile
            .resolutions
            .iter()
            .any(|allowed| allowed.eq_ignore_ascii_case(res))
        {
            return Err(MediaGenError::InvalidRequest(format!(
                "Resolution '{res}' is not supported by '{}'. Allowed: {}.",
                profile.model_id,
                profile.resolutions.join(", ")
            )));
        }
        if !args.reference_images.is_empty()
            && let Some(r2v_cap) = profile.r2v_max_resolution
            && resolution_rank(res) > resolution_rank(r2v_cap)
        {
            return Err(MediaGenError::ParamConflict(format!(
                "Model '{}' caps reference-to-video resolution at {r2v_cap} (requested {res}).",
                profile.model_id
            )));
        }
    }

    if let Some(ar) = args
        .aspect_ratio
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        && !profile
            .aspect_ratios
            .iter()
            .any(|allowed| allowed.eq_ignore_ascii_case(ar))
    {
        return Err(MediaGenError::InvalidRequest(format!(
            "Aspect ratio '{ar}' is not supported by '{}'. Allowed: {}.",
            profile.model_id,
            profile.aspect_ratios.join(", ")
        )));
    }

    if !args.keyframes.is_empty() {
        if profile.max_keyframes == 0 {
            return Err(MediaGenError::UnsupportedCapability(format!(
                "Model '{}' does not support interior keyframes.",
                profile.model_id
            )));
        }
        if args.keyframes.len() > usize::from(profile.max_keyframes) {
            return Err(MediaGenError::InvalidRequest(format!(
                "Model '{}' accepts at most {} keyframes (got {}).",
                profile.model_id,
                profile.max_keyframes,
                args.keyframes.len()
            )));
        }
        let mut grid_slots = HashSet::new();
        for kf in &args.keyframes {
            if !kf.timestamp_seconds.is_finite()
                || kf.timestamp_seconds <= 0.0
                || kf.timestamp_seconds >= f64::from(duration)
            {
                return Err(MediaGenError::InvalidRequest(format!(
                    "Keyframe timestamp {}s must be strictly between 0 and {duration}s.",
                    kf.timestamp_seconds
                )));
            }
            if profile.keyframe_grid_thirds {
                let slot = (kf.timestamp_seconds * 3.0).round() as i64;
                if !grid_slots.insert(slot) {
                    return Err(MediaGenError::ParamConflict(
                        "Keyframes collide on the 1/3-second grid; space timestamps further apart."
                            .into(),
                    ));
                }
            }
        }
    }

    if source_video.is_some() && !profile.supports_edit && !profile.supports_extend {
        return Err(MediaGenError::UnsupportedCapability(format!(
            "Model '{}' does not support source_video_path edit/extend.",
            profile.model_id
        )));
    }

    let resolved_output = match args
        .output_path
        .as_deref()
        .map(str::trim)
        .filter(|p| !p.is_empty())
    {
        Some(p) => Some(validate_output_path(p, policy)?),
        None => None,
    };

    Ok(ValidatedVideoRequest {
        profile,
        prompt,
        image_path: first_frame,
        last_frame_path: last_frame,
        keyframes: args
            .keyframes
            .iter()
            .map(|k| (k.timestamp_seconds, k.image_path.clone()))
            .collect(),
        reference_images: args.reference_images.clone(),
        duration_seconds: duration,
        aspect_ratio: args
            .aspect_ratio
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned),
        resolution,
        audio: args.audio,
        source_video_path: source_video,
        output_path: resolved_output,
    })
}

fn resolution_rank(res: &str) -> u32 {
    match res.trim().to_ascii_lowercase().as_str() {
        "360p" => 360,
        "480p" => 480,
        "720p" => 720,
        "1080p" => 1080,
        "4k" => 2160,
        _ => 0,
    }
}
