//! Offline and live-route validation of video generation requests.

use super::*;

/// Validated video request ready for execution across BYOK APIs or `grok_cli` BYOS CLI.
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

fn resolve_video_profile(
    provider: Option<&MediaProviderChoice>,
    model: Option<&str>,
    has_source_video: bool,
    has_secret: &impl Fn(&str) -> bool,
    live: &LiveRoutesSnapshot,
    prefs: &MediaProviderPrefs,
    is_circuit_open: &impl Fn(&str) -> bool,
) -> Result<&'static ModelProfile, MediaGenError> {
    if matches!(
        provider,
        Some(
            MediaProviderChoice::LocalCli
                | MediaProviderChoice::CodexCli
                | MediaProviderChoice::AntigravityCli
        )
    ) {
        return Err(MediaGenError::UnsupportedCapability(
            "Video generation is supported via official BYOK providers ('xai', 'google') or signed-in 'grok_cli'."
                .into(),
        ));
    }
    if matches!(provider, Some(MediaProviderChoice::OpenAi))
        || model.is_some_and(|m| m.to_ascii_lowercase().starts_with("sora"))
    {
        return Err(MediaGenError::DeprecatedOrShutdown(
            "OpenAI video generation (Sora / v1/videos) is permanently sunset. Use xAI (grok-imagine-video-1.5), Google (gemini-omni-1.2-flash / veo-3.1-generate-001), or Grok CLI (grok-cli-video).".into(),
        ));
    }

    if matches!(provider, Some(MediaProviderChoice::GrokCli)) {
        if let Some(m) = model.map(str::trim).filter(|m| !m.is_empty())
            && !m.eq_ignore_ascii_case(GROK_CLI_VIDEO_MODEL_ID)
        {
            return Err(MediaGenError::UnsupportedCapability(format!(
                "Provider 'grok_cli' only supports video model '{GROK_CLI_VIDEO_MODEL_ID}' (got '{m}')."
            )));
        }
        if !prefs.is_enabled(GROK_CLI_PROVIDER) {
            return Err(MediaGenError::AuthMissing(
                "Provider 'grok_cli' is turned off in Media Studio settings.".into(),
            ));
        }
        if !live.grok_cli_logged_in() {
            return Err(MediaGenError::AuthMissing(
                "Grok CLI is not signed in. Run `grok login` to use grok_cli.".into(),
            ));
        }
        return Ok(&GROK_CLI_VIDEO_PROFILE);
    }

    if let Some(model_id) = model.map(str::trim).filter(|m| !m.is_empty()) {
        if model_id.eq_ignore_ascii_case(GROK_CLI_VIDEO_MODEL_ID) {
            if let Some(p) = provider
                && *p != MediaProviderChoice::Auto
                && !p.as_str().eq_ignore_ascii_case(GROK_CLI_PROVIDER)
            {
                return Err(MediaGenError::ParamConflict(format!(
                    "Model '{GROK_CLI_VIDEO_MODEL_ID}' belongs to provider '{GROK_CLI_PROVIDER}', not '{}'.",
                    p.as_str()
                )));
            }
            if !prefs.is_enabled(GROK_CLI_PROVIDER) {
                return Err(MediaGenError::AuthMissing(
                    "Provider 'grok_cli' is turned off in Media Studio settings.".into(),
                ));
            }
            if !live.grok_cli_logged_in() {
                return Err(MediaGenError::AuthMissing(
                    "Grok CLI is not signed in. Run `grok login` to use grok_cli.".into(),
                ));
            }
            return Ok(&GROK_CLI_VIDEO_PROFILE);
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
        return Ok(profile);
    }

    match provider {
        Some(MediaProviderChoice::Google) => {
            if !prefs.is_enabled("google") {
                return Err(MediaGenError::AuthMissing(
                    "Provider 'google' is turned off in Media Studio settings.".into(),
                ));
            }
            default_model_for("google", MediaKindSpec::Video).ok_or_else(|| {
                MediaGenError::UnsupportedCapability("Google does not support video.".into())
            })
        }
        Some(MediaProviderChoice::Xai) => {
            if !prefs.is_enabled("xai") {
                return Err(MediaGenError::AuthMissing(
                    "Provider 'xai' is turned off in Media Studio settings.".into(),
                ));
            }
            default_model_for("xai", MediaKindSpec::Video).ok_or_else(|| {
                MediaGenError::UnsupportedCapability("xAI does not support video.".into())
            })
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
                        return Ok(profile);
                    }
                    if open_circuit_fallback.is_none() {
                        open_circuit_fallback = Some(profile);
                    }
                }
            }
            if !has_source_video && live.grok_cli_logged_in() && prefs.is_enabled(GROK_CLI_PROVIDER)
            {
                return Ok(&GROK_CLI_VIDEO_PROFILE);
            }
            if let Some(fallback) = open_circuit_fallback {
                return Ok(fallback);
            }
            Err(MediaGenError::AuthMissing(
                "No enabled media video provider is ready. Sign in to Grok CLI or add XAI_API_KEY / GEMINI_API_KEY in Media Studio."
                    .into(),
            ))
        }
        Some(_) => unreachable!(),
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
    let prompt = validate_prompt(&args.prompt)?;
    let has_source_video = args
        .source_video_path
        .as_deref()
        .map(str::trim)
        .is_some_and(|s| !s.is_empty());
    let profile = resolve_video_profile(
        args.provider.as_ref(),
        args.model.as_deref(),
        has_source_video,
        &has_secret,
        live,
        prefs,
        &is_circuit_open,
    )?;

    let duration = args.duration_seconds.unwrap_or_else(|| {
        if profile.provider == GROK_CLI_PROVIDER {
            GROK_CLI_VIDEO_DEFAULT_DURATION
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
        if profile.provider == GROK_CLI_PROVIDER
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
