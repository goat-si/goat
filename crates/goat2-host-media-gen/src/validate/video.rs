//! Offline and live-route validation of video generation requests across BYOK and BYOS backends.

use goat2_contracts::MediaCliAuthState;

use super::*;
use crate::byos::video_backend::{
    ByosVideoBackendSpec, ByosVideoRegistry, resolution_rank, unsupported_video_cli_error,
};

/// Validated video request ready for execution across BYOK APIs or registered BYOS CLI backends.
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

fn find_byos_backend_by_provider(
    backends: &[&'static ByosVideoBackendSpec],
    provider: &str,
) -> Option<&'static ByosVideoBackendSpec> {
    backends
        .iter()
        .copied()
        .find(|spec| spec.provider.eq_ignore_ascii_case(provider))
}

fn find_byos_backend_by_model(
    backends: &[&'static ByosVideoBackendSpec],
    model_id: &str,
) -> Option<&'static ByosVideoBackendSpec> {
    backends
        .iter()
        .copied()
        .find(|spec| spec.profile.model_id.eq_ignore_ascii_case(model_id))
}

#[allow(clippy::too_many_arguments)] // reason: resolves explicit provider, explicit model, and auto routing against BYOK and BYOS video backends
fn resolve_video_profile(
    args: &MediaGenerateVideoArgs,
    has_secret: &impl Fn(&str) -> bool,
    auth_for: &impl Fn(&str) -> MediaCliAuthState,
    prefs: &MediaProviderPrefs,
    is_circuit_open: &impl Fn(&str) -> bool,
    byos_backends: &[&'static ByosVideoBackendSpec],
) -> Result<(&'static ModelProfile, Option<&'static ByosVideoBackendSpec>), MediaGenError> {
    let provider = args.provider.as_ref();
    let model = args.model.as_deref();

    if matches!(provider, Some(MediaProviderChoice::OpenAi))
        || model.is_some_and(|m| m.to_ascii_lowercase().starts_with("sora"))
    {
        return Err(MediaGenError::DeprecatedOrShutdown(
            "OpenAI video generation (Sora / v1/videos) is permanently sunset. Use xAI (grok-imagine-video-1.5), Google (gemini-omni-1.2-flash / veo-3.1-generate-001), or Grok CLI (grok-cli-video).".into(),
        ));
    }

    if let Some(choice) = provider
        && *choice != MediaProviderChoice::Auto
        && let Some(spec) = find_byos_backend_by_provider(byos_backends, choice.as_str())
    {
        if let Some(m) = model.map(str::trim).filter(|m| !m.is_empty())
            && !m.eq_ignore_ascii_case(spec.profile.model_id)
        {
            return Err(MediaGenError::UnsupportedCapability(format!(
                "Provider '{}' only supports video model '{}' (got '{m}').",
                spec.provider, spec.profile.model_id
            )));
        }
        let readiness =
            spec.evaluate_readiness(auth_for(spec.provider), prefs.is_enabled(spec.provider));
        if !readiness.is_ready() {
            return Err(spec.unconfigured_error(readiness));
        }
        return Ok((spec.profile, Some(spec)));
    }

    if matches!(
        provider,
        Some(
            MediaProviderChoice::LocalCli
                | MediaProviderChoice::CodexCli
                | MediaProviderChoice::AntigravityCli
        )
    ) {
        return Err(unsupported_video_cli_error(byos_backends));
    }

    if let Some(model_id) = model.map(str::trim).filter(|m| !m.is_empty()) {
        if let Some(spec) = find_byos_backend_by_model(byos_backends, model_id) {
            if let Some(p) = provider
                && *p != MediaProviderChoice::Auto
                && !p.as_str().eq_ignore_ascii_case(spec.provider)
            {
                return Err(MediaGenError::ParamConflict(format!(
                    "Model '{}' belongs to provider '{}', not '{}'.",
                    spec.profile.model_id,
                    spec.provider,
                    p.as_str()
                )));
            }
            let readiness =
                spec.evaluate_readiness(auth_for(spec.provider), prefs.is_enabled(spec.provider));
            if !readiness.is_ready() {
                return Err(spec.unconfigured_error(readiness));
            }
            return Ok((spec.profile, Some(spec)));
        }
        let profile = find_model(model_id).ok_or_else(|| {
            MediaGenError::UnsupportedCapability(format!(
                "Unknown or unsupported media model '{model_id}'."
            ))
        })?;
        if profile.kind != MediaKindSpec::Video {
            return Err(MediaGenError::ParamConflict(format!(
                "Model '{}' does not support video generation.",
                profile.model_id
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
        if !prefs.is_enabled(profile.provider) {
            return Err(MediaGenError::AuthMissing(format!(
                "Provider '{}' is turned off in Media Studio settings.",
                profile.provider
            )));
        }
        return Ok((profile, None));
    }

    match provider {
        Some(MediaProviderChoice::Google) => {
            if !prefs.is_enabled("google") {
                return Err(MediaGenError::AuthMissing(
                    "Provider 'google' is turned off in Media Studio settings.".into(),
                ));
            }
            let profile = default_model_for("google", MediaKindSpec::Video).ok_or_else(|| {
                MediaGenError::UnsupportedCapability("Google does not support video.".into())
            })?;
            Ok((profile, None))
        }
        Some(MediaProviderChoice::Xai) => {
            if !prefs.is_enabled("xai") {
                return Err(MediaGenError::AuthMissing(
                    "Provider 'xai' is turned off in Media Studio settings.".into(),
                ));
            }
            let profile = default_model_for("xai", MediaKindSpec::Video).ok_or_else(|| {
                MediaGenError::UnsupportedCapability("xAI does not support video.".into())
            })?;
            Ok((profile, None))
        }
        Some(MediaProviderChoice::Unknown(other)) => Err(MediaGenError::UnsupportedCapability(
            format!("Unsupported media provider '{other}'."),
        )),
        None | Some(MediaProviderChoice::Auto) => {
            let mut open_circuit_fallback: Option<&'static ModelProfile> = None;
            for prov in ["xai", "google"] {
                if !prefs.is_enabled(prov) {
                    continue;
                }
                if let Some(profile) = default_model_for(prov, MediaKindSpec::Video)
                    && byok_has_secret(profile, has_secret)
                {
                    if !is_circuit_open(prov) {
                        return Ok((profile, None));
                    }
                    if open_circuit_fallback.is_none() {
                        open_circuit_fallback = Some(profile);
                    }
                }
            }
            let mut any_ready_byos = false;
            for &spec in byos_backends {
                let readiness = spec
                    .evaluate_readiness(auth_for(spec.provider), prefs.is_enabled(spec.provider));
                if !readiness.is_ready() {
                    continue;
                }
                any_ready_byos = true;
                if spec.supports_auto_request(args) {
                    return Ok((spec.profile, Some(spec)));
                }
            }
            if let Some(fallback) = open_circuit_fallback {
                return Ok((fallback, None));
            }
            if any_ready_byos {
                return Err(MediaGenError::UnsupportedCapability(
                    "None of the currently enabled video providers support all requested options."
                        .into(),
                ));
            }
            Err(MediaGenError::AuthMissing(
                "No enabled media video provider is ready. Sign in to a video-capable CLI or add XAI_API_KEY / GEMINI_API_KEY in Media Studio."
                    .into(),
            ))
        }
        Some(_) => Err(unsupported_video_cli_error(byos_backends)),
    }
}

pub fn validate_generate_video(
    args: &MediaGenerateVideoArgs,
    policy: &SavePathPolicy,
    has_secret: impl Fn(&str) -> bool,
) -> Result<ValidatedVideoRequest, MediaGenError> {
    validate_generate_video_live(
        args,
        policy,
        has_secret,
        &LiveRoutesSnapshot::default(),
        &MediaProviderPrefs::default(),
    )
}

pub fn validate_generate_video_live(
    args: &MediaGenerateVideoArgs,
    policy: &SavePathPolicy,
    has_secret: impl Fn(&str) -> bool,
    live: &LiveRoutesSnapshot,
    prefs: &MediaProviderPrefs,
) -> Result<ValidatedVideoRequest, MediaGenError> {
    validate_generate_video_live_with_circuit(args, policy, has_secret, live, prefs, |_| false)
}

pub fn validate_generate_video_live_with_circuit(
    args: &MediaGenerateVideoArgs,
    policy: &SavePathPolicy,
    has_secret: impl Fn(&str) -> bool,
    live: &LiveRoutesSnapshot,
    prefs: &MediaProviderPrefs,
    is_circuit_open: impl Fn(&str) -> bool,
) -> Result<ValidatedVideoRequest, MediaGenError> {
    validate_generate_video_with_backends(
        args,
        policy,
        has_secret,
        |provider| live.auth_state(provider),
        prefs,
        is_circuit_open,
        ByosVideoRegistry::default_specs(),
    )
}

#[allow(clippy::too_many_arguments)] // reason: validates video request against secrets, live CLI auth, prefs, circuits and registered BYOS video backends
pub fn validate_generate_video_with_backends(
    args: &MediaGenerateVideoArgs,
    policy: &SavePathPolicy,
    has_secret: impl Fn(&str) -> bool,
    auth_for: impl Fn(&str) -> MediaCliAuthState,
    prefs: &MediaProviderPrefs,
    is_circuit_open: impl Fn(&str) -> bool,
    byos_backends: &[&'static ByosVideoBackendSpec],
) -> Result<ValidatedVideoRequest, MediaGenError> {
    let prompt = validate_prompt(&args.prompt)?;
    let (profile, byos_spec) = resolve_video_profile(
        args,
        &has_secret,
        &auth_for,
        prefs,
        &is_circuit_open,
        byos_backends,
    )?;

    let duration = args.duration_seconds.unwrap_or_else(|| {
        if let Some(spec) = byos_spec {
            spec.default_duration_seconds
        } else if profile.durations_seconds.contains(&8) {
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
    if args.audio == Some(true) && !profile.supports_audio {
        return Err(MediaGenError::UnsupportedCapability(format!(
            "Model '{}' does not support audio output.",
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
        if byos_spec.is_some_and(|spec| spec.caps_multi_frame_resolution)
            && (last_frame.is_some() || !args.keyframes.is_empty())
            && let Some(cap) = profile.r2v_max_resolution
            && resolution_rank(res) > resolution_rank(cap)
        {
            return Err(MediaGenError::ParamConflict(format!(
                "Model '{}' caps resolution at {cap} when lastFramePath or keyframes are set (requested {res}).",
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
