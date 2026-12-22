//! Zero-latency offline & live-route validation for image and video generation parameters.
//!
//! Enforces composite `(provider, model)` identity (preventing cross-route collisions),
//! model-level capability rules, sunset notices, parameter conflict guards, reference limits,
//! keyframe grid spacing, provider ON/OFF preferences, and pre-billing/pre-spawn `output_path`
//! checks before any paid vendor HTTP call or BYOS CLI subprocess is issued.

use std::collections::HashSet;
use std::path::PathBuf;

use goat2_contracts::{
    MEDIA_PROMPT_MAX_CHARS, MediaEditImageArgs, MediaGenerateImageArgs, MediaGenerateVideoArgs,
    MediaModelCapability, MediaProviderChoice,
};

use crate::byos::antigravity_cli::{self, ANTIGRAVITY_CLI_MODEL_ID, ANTIGRAVITY_CLI_PROVIDER};
use crate::byos::codex_cli::{self, CODEX_CLI_MODEL_ID, CODEX_CLI_PROVIDER};
use crate::byos::grok_cli::{self, GROK_CLI_MODEL_ID, GROK_CLI_PROVIDER};
use crate::byos::grok_cli_video::{
    GROK_CLI_VIDEO_DEFAULT_DURATION, GROK_CLI_VIDEO_MODEL_ID, GROK_CLI_VIDEO_PROFILE,
};
use crate::byos::probe::LiveRoutesSnapshot;
use crate::capabilities::{
    MODEL_PROFILES, MediaKindSpec, ModelProfile, SECRET_VERTEX_ACCESS_TOKEN, SECRET_VERTEX_PROJECT,
    default_model_for, find_model, to_wire_capability,
};
use crate::error::MediaGenError;
use crate::provider_prefs::MediaProviderPrefs;
use crate::save_path::{SavePathPolicy, validate_output_path};

/// Validated image request ready for execution across BYOK or BYOS CLI routes.
#[derive(Debug, Clone)]
pub struct ValidatedImageRequest {
    pub provider: String,
    pub model_id: String,
    pub needs_local_mask_composite: bool,
    pub is_edit: bool,
    pub prompt: String,
    pub reference_images: Vec<String>,
    pub mask_path: Option<String>,
    pub aspect_ratio: Option<String>,
    /// Output tier or pixel size sent to the provider. For models with documented pixel sizes this
    /// is the size mapped from `aspect_ratio` when the caller gave only a ratio.
    pub resolution: Option<String>,
    /// Rendering effort, present only when the model lists it in `qualities`.
    pub quality: Option<String>,
    pub transparent_background: bool,
    pub output_format: String,
    /// `output_format` when the model offers a format choice (recorded on results and library items).
    pub requested_output_format: Option<String>,
    pub output_path: Option<PathBuf>,
}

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

#[derive(Debug, Clone)]
struct ResolvedImageCandidate {
    cap: MediaModelCapability,
    needs_local_mask_composite: bool,
}

impl ResolvedImageCandidate {
    fn from_byok(profile: &'static ModelProfile, configured: bool) -> Self {
        Self {
            cap: to_wire_capability(profile, configured),
            needs_local_mask_composite: profile.needs_local_mask_composite,
        }
    }

    fn from_cap(cap: MediaModelCapability) -> Self {
        Self {
            cap,
            needs_local_mask_composite: false,
        }
    }

    // discipline-allow: suppression-reason one predicate checks every caller-visible image option against the candidate's capability record
    #[allow(clippy::too_many_arguments)]
    fn satisfies_auto_constraints(
        &self,
        transparent_background: bool,
        has_mask: bool,
        ref_count: usize,
        aspect_ratio: Option<&str>,
        resolution: Option<&str>,
        quality: Option<&str>,
        output_format: Option<&str>,
    ) -> bool {
        if ref_count > usize::from(self.cap.max_reference_images) {
            return false;
        }
        if has_mask && !self.cap.supports_mask {
            return false;
        }
        if transparent_background && !self.cap.supports_transparent_background {
            return false;
        }
        if let Some(ar) = aspect_ratio
            && !self.cap.aspect_ratios.is_empty()
            && !self
                .cap
                .aspect_ratios
                .iter()
                .any(|allowed| allowed.eq_ignore_ascii_case(ar))
        {
            return false;
        }
        if let Some(res) = resolution
            && !self.cap.resolutions.is_empty()
            && !self
                .cap
                .resolutions
                .iter()
                .any(|allowed| allowed.eq_ignore_ascii_case(res))
        {
            return false;
        }
        if let Some(q) = quality
            && !self
                .cap
                .qualities
                .iter()
                .any(|allowed| allowed.eq_ignore_ascii_case(q))
        {
            return false;
        }
        if let Some(format) = output_format
            && !format_is_offered(&self.cap, format)
        {
            return false;
        }
        true
    }
}

/// Normalize an `output_format` argument (`jpg` reads as `jpeg`); empty reads as absent.
fn normalize_output_format(raw: Option<&str>) -> Option<String> {
    raw.map(|f| f.trim().to_ascii_lowercase())
        .filter(|f| !f.is_empty())
        .map(|f| if f == "jpg" { "jpeg".to_owned() } else { f })
}

/// True when the model can return `format`. A model without a format choice returns PNG-labelled
/// output as before, so an explicit `png` stays accepted there.
fn format_is_offered(cap: &MediaModelCapability, format: &str) -> bool {
    if cap.output_formats.is_empty() {
        return format.eq_ignore_ascii_case("png");
    }
    cap.output_formats
        .iter()
        .any(|allowed| allowed.eq_ignore_ascii_case(format))
}

/// `1536x1024` -> `(1536, 1024)`.
fn parse_pixel_size(raw: &str) -> Option<(u32, u32)> {
    let (w, h) = raw
        .trim()
        .to_ascii_lowercase()
        .split_once('x')
        .map(|(w, h)| (w.trim().parse::<u32>(), h.trim().parse::<u32>()))?;
    Some((w.ok()?, h.ok()?))
}

/// Map the requested ratio to the model's documented pixel size, keeping explicit pixel sizes.
///
/// Applies only to models whose `outputSizes` are exact documented sizes and whose resolutions are
/// pixel strings (OpenAI). A ratio alone becomes its documented size. A ratio plus the matching
/// pixel size passes unchanged. A ratio plus a different pixel size is a request error, raised
/// before any billable call.
fn resolve_documented_size(
    cap: &MediaModelCapability,
    aspect_ratio: Option<&str>,
    resolution: Option<&str>,
) -> Result<Option<String>, MediaGenError> {
    let resolution = resolution.map(str::trim).filter(|s| !s.is_empty());
    let uses_pixel_sizes = !cap.output_sizes.is_empty()
        && !cap.output_sizes_approximate
        && cap
            .resolutions
            .iter()
            .any(|r| parse_pixel_size(r).is_some());
    let Some(ratio) = aspect_ratio.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(resolution.map(str::to_owned));
    };
    if !uses_pixel_sizes {
        return Ok(resolution.map(str::to_owned));
    }
    let Some(size) = cap
        .output_sizes
        .iter()
        .find(|size| size.aspect_ratio.eq_ignore_ascii_case(ratio))
    else {
        // The aspect ratio check reports ratios the model does not offer.
        return Ok(resolution.map(str::to_owned));
    };
    let mapped = format!("{}x{}", size.width, size.height);
    match resolution {
        None => Ok(Some(mapped)),
        Some(res) if res.eq_ignore_ascii_case("auto") => Ok(Some(mapped)),
        Some(res) => match parse_pixel_size(res) {
            Some((w, h)) if w == size.width && h == size.height => Ok(Some(mapped)),
            Some(_) => Err(MediaGenError::ParamConflict(format!(
                "Aspect ratio '{ratio}' maps to size {mapped} on '{}', but resolution '{res}' was requested. Send one of them, or a matching pair.",
                cap.model_id
            ))),
            None => Ok(Some(res.to_owned())),
        },
    }
}

fn byok_has_secret(profile: &ModelProfile, has_secret: &impl Fn(&str) -> bool) -> bool {
    if profile.required_secret == SECRET_VERTEX_ACCESS_TOKEN {
        has_secret(SECRET_VERTEX_ACCESS_TOKEN) && has_secret(SECRET_VERTEX_PROJECT)
    } else {
        has_secret(profile.required_secret)
    }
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

// discipline-allow: suppression-reason composite route resolver evaluates explicit provider, explicit model collisions, and auto priority cleanly in one place
#[allow(clippy::too_many_arguments)]
fn resolve_image_candidate(
    provider: Option<&MediaProviderChoice>,
    model: Option<&str>,
    transparent_background: bool,
    has_mask: bool,
    ref_count: usize,
    aspect_ratio: Option<&str>,
    resolution: Option<&str>,
    quality: Option<&str>,
    output_format: Option<&str>,
    has_secret: &impl Fn(&str) -> bool,
    live: &LiveRoutesSnapshot,
    prefs: &MediaProviderPrefs,
    is_circuit_open: &impl Fn(&str) -> bool,
) -> Result<ResolvedImageCandidate, MediaGenError> {
    if let Some(MediaProviderChoice::LocalCli) = provider {
        return Err(MediaGenError::UnsupportedCapability(
            "provider='local_cli' is deprecated. Choose 'codex_cli', 'antigravity_cli', 'grok_cli', 'auto', 'google', 'openai', or 'xai'.".into(),
        ));
    }
    if let Some(MediaProviderChoice::Unknown(other)) = provider {
        return Err(MediaGenError::UnsupportedCapability(format!(
            "Unsupported media provider '{other}'."
        )));
    }

    let model_id = model.map(str::trim).filter(|m| !m.is_empty());

    // 1. Explicit provider -> resolve strictly within that provider (zero cross-route failover).
    match provider {
        Some(MediaProviderChoice::CodexCli) => {
            if let Some(m) = model_id
                && !m.eq_ignore_ascii_case(CODEX_CLI_MODEL_ID)
            {
                return Err(MediaGenError::ParamConflict(format!(
                    "Model '{m}' does not belong to provider '{CODEX_CLI_PROVIDER}'."
                )));
            }
            if !prefs.is_enabled(CODEX_CLI_PROVIDER) {
                return Err(MediaGenError::AuthMissing(
                    "Codex CLI is turned off in Media Studio settings.".into(),
                ));
            }
            if !live.codex_cli_logged_in() {
                return Err(MediaGenError::AuthMissing(
                    "Codex CLI is not signed in. Run `codex login` to use codex_cli.".into(),
                ));
            }
            return Ok(ResolvedImageCandidate::from_cap(codex_cli::capability(
                true,
            )));
        }
        Some(MediaProviderChoice::AntigravityCli) => {
            if let Some(m) = model_id
                && !m.eq_ignore_ascii_case(ANTIGRAVITY_CLI_MODEL_ID)
            {
                return Err(MediaGenError::ParamConflict(format!(
                    "Model '{m}' does not belong to provider '{ANTIGRAVITY_CLI_PROVIDER}'."
                )));
            }
            if !prefs.is_enabled(ANTIGRAVITY_CLI_PROVIDER) {
                return Err(MediaGenError::AuthMissing(
                    "Antigravity CLI is turned off in Media Studio settings.".into(),
                ));
            }
            if !live.antigravity_cli_logged_in() {
                return Err(MediaGenError::AuthMissing(
                    "Antigravity CLI is not signed in. Run `agy login` to use antigravity_cli."
                        .into(),
                ));
            }
            return Ok(ResolvedImageCandidate::from_cap(
                antigravity_cli::capability(true),
            ));
        }
        Some(MediaProviderChoice::GrokCli) => {
            if let Some(m) = model_id
                && !m.eq_ignore_ascii_case(GROK_CLI_MODEL_ID)
            {
                return Err(MediaGenError::ParamConflict(format!(
                    "Model '{m}' does not belong to provider '{GROK_CLI_PROVIDER}'."
                )));
            }
            if !prefs.is_enabled(GROK_CLI_PROVIDER) {
                return Err(MediaGenError::AuthMissing(
                    "Grok CLI is turned off in Media Studio settings.".into(),
                ));
            }
            if !live.grok_cli_logged_in() {
                return Err(MediaGenError::AuthMissing(
                    "Grok CLI is not signed in. Run `grok login` to use grok_cli.".into(),
                ));
            }
            return Ok(ResolvedImageCandidate::from_cap(grok_cli::capability(true)));
        }
        Some(
            p @ (MediaProviderChoice::OpenAi
            | MediaProviderChoice::Google
            | MediaProviderChoice::Xai),
        ) => {
            let prov_str = p.as_str();
            if !prefs.is_enabled(prov_str) {
                return Err(MediaGenError::AuthMissing(format!(
                    "Provider '{prov_str}' is turned off in Media Studio settings."
                )));
            }
            let profile = match model_id {
                Some(m) => {
                    let prof = find_model(m).ok_or_else(|| {
                        MediaGenError::UnsupportedCapability(format!(
                            "Unknown or unsupported media model '{m}'."
                        ))
                    })?;
                    if prof.kind != MediaKindSpec::Image {
                        return Err(MediaGenError::ParamConflict(format!(
                            "Model '{}' does not support image generation.",
                            prof.model_id
                        )));
                    }
                    if !prof.provider.eq_ignore_ascii_case(prov_str) {
                        return Err(MediaGenError::ParamConflict(format!(
                            "Model '{}' belongs to provider '{}', not '{prov_str}'.",
                            prof.model_id, prof.provider
                        )));
                    }
                    prof
                }
                None => default_model_for(prov_str, MediaKindSpec::Image).ok_or_else(|| {
                    MediaGenError::UnsupportedCapability(format!(
                        "Provider '{prov_str}' does not support image generation."
                    ))
                })?,
            };
            let ready = byok_has_secret(profile, has_secret);
            return Ok(ResolvedImageCandidate::from_byok(profile, ready));
        }
        None | Some(MediaProviderChoice::Auto) => {}
        Some(MediaProviderChoice::LocalCli | MediaProviderChoice::Unknown(_)) => unreachable!(),
    }

    // 2. Unspecified provider (`auto`) with explicit `model`: composite lookup with collision guard.
    if let Some(m) = model_id {
        let mut ready_matches: Vec<ResolvedImageCandidate> = Vec::new();
        let mut static_match: Option<ResolvedImageCandidate> = None;

        if let Some(prof) = find_model(m) {
            if prof.kind != MediaKindSpec::Image {
                return Err(MediaGenError::ParamConflict(format!(
                    "Model '{}' does not support image generation.",
                    prof.model_id
                )));
            }
            let enabled = prefs.is_enabled(prof.provider);
            let ready = enabled && byok_has_secret(prof, has_secret);
            let cand = ResolvedImageCandidate::from_byok(prof, ready);
            if ready {
                ready_matches.push(cand.clone());
            }
            if enabled {
                static_match = Some(cand);
            }
        }
        if m.eq_ignore_ascii_case(CODEX_CLI_MODEL_ID) {
            let ready = live.codex_cli_logged_in() && prefs.is_enabled(CODEX_CLI_PROVIDER);
            if ready {
                ready_matches.push(ResolvedImageCandidate::from_cap(codex_cli::capability(
                    true,
                )));
            } else {
                return Err(MediaGenError::AuthMissing(
                    "Codex CLI is not signed in or is turned off in Media Studio settings.".into(),
                ));
            }
        }
        if m.eq_ignore_ascii_case(ANTIGRAVITY_CLI_MODEL_ID) {
            let ready =
                live.antigravity_cli_logged_in() && prefs.is_enabled(ANTIGRAVITY_CLI_PROVIDER);
            if ready {
                ready_matches.push(ResolvedImageCandidate::from_cap(
                    antigravity_cli::capability(true),
                ));
            } else {
                return Err(MediaGenError::AuthMissing(
                    "Antigravity CLI is not signed in or is turned off in Media Studio settings."
                        .into(),
                ));
            }
        }
        if m.eq_ignore_ascii_case(GROK_CLI_MODEL_ID) {
            let ready = live.grok_cli_logged_in() && prefs.is_enabled(GROK_CLI_PROVIDER);
            if ready {
                ready_matches.push(ResolvedImageCandidate::from_cap(grok_cli::capability(true)));
            } else {
                return Err(MediaGenError::AuthMissing(
                    "Grok CLI is not signed in or is turned off in Media Studio settings.".into(),
                ));
            }
        }

        if ready_matches.len() > 1 {
            let routes: Vec<&str> = ready_matches
                .iter()
                .map(|c| c.cap.provider.as_str())
                .collect();
            return Err(MediaGenError::ParamConflict(format!(
                "Model '{m}' is available on multiple configured routes ({}). Pass 'provider' explicitly to choose a route.",
                routes.join(", ")
            )));
        }
        if let Some(one) = ready_matches.into_iter().next() {
            return Ok(one);
        }
        if let Some(fallback_static) = static_match {
            return Ok(fallback_static);
        }
        if let Some(prof) = find_model(m)
            && !prefs.is_enabled(prof.provider)
        {
            return Err(MediaGenError::AuthMissing(format!(
                "Provider '{}' for model '{}' is turned off in Media Studio settings.",
                prof.provider, prof.model_id
            )));
        }
        return Err(MediaGenError::UnsupportedCapability(format!(
            "Unknown or unsupported media model '{m}'."
        )));
    }

    // 3. `auto` with no explicit model: priority BYOK -> BYOS CLI matching constraints.
    let mut ready_candidates: Vec<ResolvedImageCandidate> = Vec::new();
    for prov in ["google", "openai", "xai"] {
        if !prefs.is_enabled(prov) {
            continue;
        }
        for prof in MODEL_PROFILES
            .iter()
            .filter(|p| p.provider == prov && p.kind == MediaKindSpec::Image)
        {
            if byok_has_secret(prof, has_secret) {
                ready_candidates.push(ResolvedImageCandidate::from_byok(prof, true));
            }
        }
    }
    if live.codex_cli_logged_in() && prefs.is_enabled(CODEX_CLI_PROVIDER) {
        ready_candidates.push(ResolvedImageCandidate::from_cap(codex_cli::capability(
            true,
        )));
    }
    if live.antigravity_cli_logged_in() && prefs.is_enabled(ANTIGRAVITY_CLI_PROVIDER) {
        ready_candidates.push(ResolvedImageCandidate::from_cap(
            antigravity_cli::capability(true),
        ));
    }
    if live.grok_cli_logged_in() && prefs.is_enabled(GROK_CLI_PROVIDER) {
        ready_candidates.push(ResolvedImageCandidate::from_cap(grok_cli::capability(true)));
    }

    if ready_candidates.is_empty() {
        return Err(MediaGenError::AuthMissing(
            "No enabled media image provider is ready. Sign in to Codex, Antigravity, or Grok CLI, or add an API key in Media Studio."
                .into(),
        ));
    }

    // Deprioritize open-circuit BYOK providers behind healthy candidates without dropping them,
    // so `Auto` routes around tripped vendors when a healthy fallback exists and still surfaces an
    // honest `circuit_open` error if only tripped providers are configured.
    ready_candidates.sort_by_key(|c| is_circuit_open(&c.cap.provider));

    let trimmed_ar = aspect_ratio.map(str::trim).filter(|s| !s.is_empty());
    let trimmed_res = resolution.map(str::trim).filter(|s| !s.is_empty());
    let trimmed_quality = quality.map(str::trim).filter(|s| !s.is_empty());
    let normalized_format = normalize_output_format(output_format);
    if let Some(matched) = ready_candidates.into_iter().find(|c| {
        c.satisfies_auto_constraints(
            transparent_background,
            has_mask,
            ref_count,
            trimmed_ar,
            trimmed_res,
            trimmed_quality,
            normalized_format.as_deref(),
        )
    }) {
        return Ok(matched);
    }

    Err(MediaGenError::UnsupportedCapability(
        "None of the currently enabled media providers support all requested image options (e.g. transparentBackground, mask, aspectRatio, resolution, quality, outputFormat, or reference count)."
            .into(),
    ))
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

pub fn validate_generate_image(
    args: &MediaGenerateImageArgs,
    policy: &SavePathPolicy,
    has_secret: impl Fn(&str) -> bool,
) -> Result<ValidatedImageRequest, MediaGenError> {
    validate_generate_image_live(
        args,
        policy,
        has_secret,
        &LiveRoutesSnapshot::default(),
        &MediaProviderPrefs::default(),
    )
}

pub fn validate_generate_image_live(
    args: &MediaGenerateImageArgs,
    policy: &SavePathPolicy,
    has_secret: impl Fn(&str) -> bool,
    live: &LiveRoutesSnapshot,
    prefs: &MediaProviderPrefs,
) -> Result<ValidatedImageRequest, MediaGenError> {
    validate_generate_image_live_with_circuit(args, policy, has_secret, live, prefs, |_| false)
}

pub fn validate_generate_image_live_with_circuit(
    args: &MediaGenerateImageArgs,
    policy: &SavePathPolicy,
    has_secret: impl Fn(&str) -> bool,
    live: &LiveRoutesSnapshot,
    prefs: &MediaProviderPrefs,
    is_circuit_open: impl Fn(&str) -> bool,
) -> Result<ValidatedImageRequest, MediaGenError> {
    let prompt = validate_prompt(&args.prompt)?;
    let transparent = args.transparent_background.unwrap_or(false);
    let resolved = resolve_image_candidate(
        args.provider.as_ref(),
        args.model.as_deref(),
        transparent,
        false,
        args.reference_images.len(),
        args.aspect_ratio.as_deref(),
        args.resolution.as_deref(),
        args.quality.as_deref(),
        args.output_format.as_deref(),
        &has_secret,
        live,
        prefs,
        &is_circuit_open,
    )?;
    validate_image_common(
        resolved,
        !args.reference_images.is_empty(),
        prompt,
        &args.reference_images,
        None,
        args.aspect_ratio.as_deref(),
        args.resolution.as_deref(),
        args.quality.as_deref(),
        transparent,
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
    validate_edit_image_live(
        args,
        policy,
        has_secret,
        &LiveRoutesSnapshot::default(),
        &MediaProviderPrefs::default(),
    )
}

pub fn validate_edit_image_live(
    args: &MediaEditImageArgs,
    policy: &SavePathPolicy,
    has_secret: impl Fn(&str) -> bool,
    live: &LiveRoutesSnapshot,
    prefs: &MediaProviderPrefs,
) -> Result<ValidatedImageRequest, MediaGenError> {
    validate_edit_image_live_with_circuit(args, policy, has_secret, live, prefs, |_| false)
}

pub fn validate_edit_image_live_with_circuit(
    args: &MediaEditImageArgs,
    policy: &SavePathPolicy,
    has_secret: impl Fn(&str) -> bool,
    live: &LiveRoutesSnapshot,
    prefs: &MediaProviderPrefs,
    is_circuit_open: impl Fn(&str) -> bool,
) -> Result<ValidatedImageRequest, MediaGenError> {
    let prompt = validate_prompt(&args.prompt)?;
    if args.reference_images.is_empty() {
        return Err(MediaGenError::InvalidRequest(
            "media.edit_image requires at least one image in referenceImages.".into(),
        ));
    }
    let transparent = args.transparent_background.unwrap_or(false);
    let has_mask = args
        .mask_path
        .as_deref()
        .map(str::trim)
        .is_some_and(|s| !s.is_empty());
    let resolved = resolve_image_candidate(
        args.provider.as_ref(),
        args.model.as_deref(),
        transparent,
        has_mask,
        args.reference_images.len(),
        args.aspect_ratio.as_deref(),
        args.resolution.as_deref(),
        args.quality.as_deref(),
        args.output_format.as_deref(),
        &has_secret,
        live,
        prefs,
        &is_circuit_open,
    )?;
    validate_image_common(
        resolved,
        true,
        prompt,
        &args.reference_images,
        args.mask_path.as_deref(),
        args.aspect_ratio.as_deref(),
        args.resolution.as_deref(),
        args.quality.as_deref(),
        transparent,
        args.output_format.as_deref(),
        args.output_path.as_deref(),
        policy,
    )
}

// discipline-allow: suppression-reason shared image/edit validation helper checks each validated request field explicitly
#[allow(clippy::too_many_arguments)]
fn validate_image_common(
    resolved: ResolvedImageCandidate,
    is_edit: bool,
    prompt: String,
    reference_images: &[String],
    mask_path: Option<&str>,
    aspect_ratio: Option<&str>,
    resolution: Option<&str>,
    quality: Option<&str>,
    transparent_background: bool,
    output_format: Option<&str>,
    output_path: Option<&str>,
    policy: &SavePathPolicy,
) -> Result<ValidatedImageRequest, MediaGenError> {
    let cap = &resolved.cap;
    if reference_images.len() > usize::from(cap.max_reference_images) {
        return Err(MediaGenError::InvalidRequest(format!(
            "Model '{}' accepts at most {} reference images (got {}).",
            cap.model_id,
            cap.max_reference_images,
            reference_images.len()
        )));
    }
    let mask = mask_path
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .map(str::to_owned);
    if mask.is_some() && !cap.supports_mask {
        return Err(MediaGenError::UnsupportedCapability(format!(
            "Model '{}' does not support mask inpainting. Use gemini-nano-banana-3 or gpt-image-2.6-sunburst.",
            cap.model_id
        )));
    }
    let explicit_format = normalize_output_format(output_format);
    let format = explicit_format.clone().unwrap_or_else(|| "png".to_owned());
    if !matches!(format.as_str(), "png" | "webp" | "jpeg") {
        return Err(MediaGenError::InvalidRequest(format!(
            "Unsupported output_format '{format}'. Expected png, webp, or jpeg."
        )));
    }
    if transparent_background {
        if !cap.supports_transparent_background {
            return Err(MediaGenError::UnsupportedCapability(format!(
                "Model '{}' does not support transparentBackground. Use gemini-nano-banana-3, gpt-image-2.6-*, or codex_cli.",
                cap.model_id
            )));
        }
        if format == "jpeg" {
            return Err(MediaGenError::ParamConflict(
                "transparentBackground=true conflicts with JPEG output; use png or webp.".into(),
            ));
        }
    }
    if let Some(requested) = explicit_format.as_deref()
        && !format_is_offered(cap, requested)
    {
        return Err(if cap.output_formats.is_empty() {
            MediaGenError::UnsupportedCapability(format!(
                "Model '{}' offers no output format choice; omit outputFormat (got '{requested}').",
                cap.model_id
            ))
        } else {
            MediaGenError::InvalidRequest(format!(
                "Output format '{requested}' is not supported by '{}'. Allowed: {}.",
                cap.model_id,
                cap.output_formats.join(", ")
            ))
        });
    }
    let quality = quality
        .map(|q| q.trim().to_ascii_lowercase())
        .filter(|q| !q.is_empty());
    if let Some(q) = quality.as_deref()
        && !cap
            .qualities
            .iter()
            .any(|allowed| allowed.eq_ignore_ascii_case(q))
    {
        return Err(if cap.qualities.is_empty() {
            MediaGenError::UnsupportedCapability(format!(
                "Model '{}' offers no quality choice; omit quality (got '{q}').",
                cap.model_id
            ))
        } else {
            MediaGenError::InvalidRequest(format!(
                "Quality '{q}' is not supported by '{}'. Allowed: {}.",
                cap.model_id,
                cap.qualities.join(", ")
            ))
        });
    }
    if let Some(ar) = aspect_ratio.map(str::trim).filter(|s| !s.is_empty())
        && !cap.aspect_ratios.is_empty()
        && !cap
            .aspect_ratios
            .iter()
            .any(|allowed| allowed.eq_ignore_ascii_case(ar))
    {
        return Err(MediaGenError::InvalidRequest(format!(
            "Aspect ratio '{ar}' is not supported by '{}'. Allowed: {}.",
            cap.model_id,
            cap.aspect_ratios.join(", ")
        )));
    }
    if let Some(res) = resolution.map(str::trim).filter(|s| !s.is_empty())
        && !cap.resolutions.is_empty()
        && !cap
            .resolutions
            .iter()
            .any(|allowed| allowed.eq_ignore_ascii_case(res))
    {
        return Err(MediaGenError::InvalidRequest(format!(
            "Resolution '{res}' is not supported by '{}'. Allowed: {}.",
            cap.model_id,
            cap.resolutions.join(", ")
        )));
    }
    let sent_resolution = resolve_documented_size(cap, aspect_ratio, resolution)?;
    let requested_output_format = if cap.output_formats.is_empty() {
        None
    } else {
        Some(format.clone())
    };
    let resolved_output = match output_path.map(str::trim).filter(|p| !p.is_empty()) {
        Some(p) => Some(validate_output_path(p, policy)?),
        None => None,
    };

    Ok(ValidatedImageRequest {
        provider: resolved.cap.provider,
        model_id: resolved.cap.model_id,
        needs_local_mask_composite: resolved.needs_local_mask_composite,
        is_edit,
        prompt,
        reference_images: reference_images.to_vec(),
        mask_path: mask,
        aspect_ratio: aspect_ratio
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty()),
        resolution: sent_resolution,
        quality,
        transparent_background,
        output_format: format,
        requested_output_format,
        output_path: resolved_output,
    })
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
