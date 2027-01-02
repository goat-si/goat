//! BYOS video-generation capability plumbing, backend registry, and bounded validation.
//!
//! Additional video-capable subscription CLI backends implement [`ByosVideoBackend`] and declare a
//! bounded [`ByosVideoBackendSpec`]. Capabilities, readiness checks, auto-routing, and pre-spawn
//! validation derive from the registered specs rather than per-CLI hardcoding.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::{
    MEDIA_GENERATED_VIDEO_MAX_BYTES, MEDIA_MAX_KEYFRAMES, MEDIA_MAX_REFERENCE_IMAGES,
    MEDIA_MAX_VIDEO_DURATION_SECS, MediaCliAuthState, MediaGenerateVideoArgs, MediaModelCapability,
};

use crate::byos::ByosCliRunner;
use crate::byos::antigravity_cli::ANTIGRAVITY_CLI_PROVIDER;
use crate::byos::codex_cli::CODEX_CLI_PROVIDER;
use crate::byos::grok_cli::GROK_CLI_PROVIDER;
use crate::byos::grok_cli_video::{self, GROK_CLI_VIDEO_DEFAULT_DURATION, GROK_CLI_VIDEO_PROFILE};
use crate::byos::grok_launch::{self, GrokCliLaunch};
use crate::byos::probe::ByosRuntime;
use crate::capabilities::{MediaKindSpec, ModelProfile, find_model, to_byos_wire_capability};
use crate::download::DownloadPolicy;
use crate::error::MediaGenError;
use crate::inputs::AdmittedMediaInput;
use crate::provider_prefs::MediaProviderPrefs;
use crate::providers::ProviderMediaOutput;
use crate::validate::ValidatedVideoRequest;

/// Hard upper bound on execution timeout for any BYOS video CLI backend (10 minutes).
pub const MAX_BYOS_VIDEO_TIMEOUT_SECS: u64 = 600;

/// Static capability and execution bounds for one video-capable BYOS CLI backend.
#[derive(Debug, Clone, Copy)]
pub struct ByosVideoBackendSpec {
    pub provider: &'static str,
    pub display_name: &'static str,
    pub route_detail: &'static str,
    pub login_hint: &'static str,
    pub install_hint: &'static str,
    pub default_duration_seconds: u32,
    pub max_exec_timeout_secs: u64,
    pub max_output_bytes: usize,
    pub caps_multi_frame_resolution: bool,
    pub profile: &'static ModelProfile,
}

/// Readiness classification for a registered BYOS video backend.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ByosVideoReadiness {
    Ready,
    DisabledInSettings,
    CliNotInstalled,
    CliNotSignedIn,
}

impl ByosVideoReadiness {
    pub fn is_ready(self) -> bool {
        matches!(self, Self::Ready)
    }
}

/// Structured capability and readiness snapshot for one BYOS video backend.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ByosVideoBackendStatus {
    pub provider: &'static str,
    pub model_id: &'static str,
    pub display_name: &'static str,
    pub route_detail: &'static str,
    pub auth_state: MediaCliAuthState,
    pub enabled: bool,
    pub readiness: ByosVideoReadiness,
    pub capability: MediaModelCapability,
}

/// Admitted media inputs handed to a [`ByosVideoBackend`] during execution.
pub struct ByosVideoExecutionInputs<'a> {
    pub first_frame: Option<&'a AdmittedMediaInput>,
    pub last_frame: Option<&'a AdmittedMediaInput>,
    pub keyframes: &'a [(f64, AdmittedMediaInput)],
    pub references: &'a [AdmittedMediaInput],
    pub source_video: Option<&'a AdmittedMediaInput>,
}

/// Pluggable execution and readiness probe contract for video-capable BYOS CLI backends.
#[async_trait]
pub trait ByosVideoBackend: Send + Sync {
    fn spec(&self) -> &'static ByosVideoBackendSpec;

    async fn probe(
        &self,
        runner: &dyn ByosCliRunner,
        data_dir: &Path,
        runtime: &ByosRuntime,
    ) -> MediaCliAuthState;

    async fn run_video(
        &self,
        req: &ValidatedVideoRequest,
        inputs: ByosVideoExecutionInputs<'_>,
        runner: &dyn ByosCliRunner,
        data_dir: &Path,
        runtime: &ByosRuntime,
        download_policy: DownloadPolicy,
    ) -> Result<ProviderMediaOutput, MediaGenError>;
}

/// Built-in Grok CLI video backend descriptor.
pub static GROK_CLI_VIDEO_BACKEND_SPEC: ByosVideoBackendSpec = ByosVideoBackendSpec {
    provider: GROK_CLI_PROVIDER,
    display_name: "Grok CLI",
    route_detail: "grok CLI",
    login_hint: "Run `grok login` to use grok_cli.",
    install_hint: "Install the `grok` CLI and ensure it is on PATH.",
    default_duration_seconds: GROK_CLI_VIDEO_DEFAULT_DURATION,
    // Covers model lookup + 420s CLI generation + 120s signed-URL download budget.
    max_exec_timeout_secs: 550,
    max_output_bytes: MEDIA_GENERATED_VIDEO_MAX_BYTES,
    caps_multi_frame_resolution: true,
    profile: &GROK_CLI_VIDEO_PROFILE,
};

impl ByosVideoBackendSpec {
    /// Verify that a BYOS video backend descriptor respects contract and safety ceilings.
    pub fn validate_spec(&self) -> Result<(), MediaGenError> {
        if self.provider.trim().is_empty()
            || self.display_name.trim().is_empty()
            || self.route_detail.trim().is_empty()
            || self.login_hint.trim().is_empty()
            || self.install_hint.trim().is_empty()
            || self.profile.model_id.trim().is_empty()
            || self.profile.display_name.trim().is_empty()
        {
            return Err(MediaGenError::InvalidRequest(
                "BYOS video backend spec requires non-empty provider, model, display, and guidance fields."
                    .into(),
            ));
        }
        if matches!(
            self.provider.trim().to_ascii_lowercase().as_str(),
            "openai" | "google" | "xai" | "auto" | "local_cli"
        ) {
            return Err(MediaGenError::InvalidRequest(format!(
                "BYOS video backend provider '{}' is reserved.",
                self.provider
            )));
        }
        if !self.profile.provider.eq_ignore_ascii_case(self.provider) {
            return Err(MediaGenError::InvalidRequest(format!(
                "BYOS video backend provider '{}' does not match profile provider '{}'.",
                self.provider, self.profile.provider
            )));
        }
        if self.profile.kind != MediaKindSpec::Video {
            return Err(MediaGenError::InvalidRequest(format!(
                "BYOS video backend '{}' must declare MediaKindSpec::Video.",
                self.provider
            )));
        }
        if self.profile.durations_seconds.is_empty()
            || self
                .profile
                .durations_seconds
                .iter()
                .any(|&d| d == 0 || d > MEDIA_MAX_VIDEO_DURATION_SECS)
        {
            return Err(MediaGenError::InvalidRequest(format!(
                "BYOS video backend '{}' durations must be non-empty and within 1..={MEDIA_MAX_VIDEO_DURATION_SECS}s.",
                self.provider
            )));
        }
        if !self
            .profile
            .durations_seconds
            .contains(&self.default_duration_seconds)
        {
            return Err(MediaGenError::InvalidRequest(format!(
                "BYOS video backend '{}' default duration {}s is not in its advertised durations.",
                self.provider, self.default_duration_seconds
            )));
        }
        if usize::from(self.profile.max_reference_images) > MEDIA_MAX_REFERENCE_IMAGES {
            return Err(MediaGenError::InvalidRequest(format!(
                "BYOS video backend '{}' exceeds max reference image ceiling ({MEDIA_MAX_REFERENCE_IMAGES}).",
                self.provider
            )));
        }
        if usize::from(self.profile.max_keyframes) > MEDIA_MAX_KEYFRAMES {
            return Err(MediaGenError::InvalidRequest(format!(
                "BYOS video backend '{}' exceeds max keyframe ceiling ({MEDIA_MAX_KEYFRAMES}).",
                self.provider
            )));
        }
        if self.max_exec_timeout_secs == 0
            || self.max_exec_timeout_secs > MAX_BYOS_VIDEO_TIMEOUT_SECS
        {
            return Err(MediaGenError::InvalidRequest(format!(
                "BYOS video backend '{}' timeout must be within 1..={MAX_BYOS_VIDEO_TIMEOUT_SECS}s.",
                self.provider
            )));
        }
        if self.max_output_bytes == 0 || self.max_output_bytes > MEDIA_GENERATED_VIDEO_MAX_BYTES {
            return Err(MediaGenError::InvalidRequest(format!(
                "BYOS video backend '{}' max_output_bytes must be within 1..={MEDIA_GENERATED_VIDEO_MAX_BYTES}.",
                self.provider
            )));
        }
        if let Some(cap) = self.profile.r2v_max_resolution
            && !self.profile.resolutions.is_empty()
            && !self
                .profile
                .resolutions
                .iter()
                .any(|r| r.eq_ignore_ascii_case(cap))
        {
            return Err(MediaGenError::InvalidRequest(format!(
                "BYOS video backend '{}' r2v_max_resolution '{cap}' is not in its advertised resolutions.",
                self.provider
            )));
        }
        Ok(())
    }

    /// Build the structured wire capability record advertised in `MediaCapabilitiesResponse`.
    pub fn to_wire_capability(&self, configured: bool) -> MediaModelCapability {
        to_byos_wire_capability(self.profile, self.route_detail, configured)
    }

    /// Classify readiness from live CLI auth state and user provider preferences.
    pub fn evaluate_readiness(&self, auth: MediaCliAuthState, enabled: bool) -> ByosVideoReadiness {
        if !enabled {
            return ByosVideoReadiness::DisabledInSettings;
        }
        match auth {
            MediaCliAuthState::SignedIn => ByosVideoReadiness::Ready,
            MediaCliAuthState::NotInstalled => ByosVideoReadiness::CliNotInstalled,
            MediaCliAuthState::NotSignedIn | MediaCliAuthState::Unknown(_) => {
                ByosVideoReadiness::CliNotSignedIn
            }
        }
    }

    /// Build the full status and wire capability snapshot for this backend.
    pub fn status(&self, auth: MediaCliAuthState, enabled: bool) -> ByosVideoBackendStatus {
        let readiness = self.evaluate_readiness(auth.clone(), enabled);
        ByosVideoBackendStatus {
            provider: self.provider,
            model_id: self.profile.model_id,
            display_name: self.display_name,
            route_detail: self.route_detail,
            auth_state: auth,
            enabled,
            readiness,
            capability: self.to_wire_capability(readiness.is_ready()),
        }
    }

    /// Return a typed `auth_missing` error explaining why an unconfigured backend cannot run.
    pub fn unconfigured_error(&self, readiness: ByosVideoReadiness) -> MediaGenError {
        match readiness {
            ByosVideoReadiness::DisabledInSettings => MediaGenError::AuthMissing(format!(
                "Provider '{}' is turned off in Media Studio settings.",
                self.provider
            )),
            ByosVideoReadiness::CliNotInstalled => MediaGenError::AuthMissing(format!(
                "{} is not installed or not found on PATH. {}",
                self.display_name, self.install_hint
            )),
            ByosVideoReadiness::CliNotSignedIn => MediaGenError::AuthMissing(format!(
                "{} is not signed in. {}",
                self.display_name, self.login_hint
            )),
            ByosVideoReadiness::Ready => MediaGenError::Provider(format!(
                "{} unexpectedly reported unconfigured while ready.",
                self.display_name
            )),
        }
    }

    /// Pre-spawn bounded request validation shared by BYOS video backends.
    pub fn validate_request_bounds(
        &self,
        req: &ValidatedVideoRequest,
        has_first_frame: bool,
        has_last_frame: bool,
        keyframe_count: usize,
        reference_count: usize,
    ) -> Result<(), MediaGenError> {
        if req.source_video_path.is_some()
            && !self.profile.supports_edit
            && !self.profile.supports_extend
        {
            return Err(MediaGenError::UnsupportedCapability(format!(
                "{} video generation does not support sourceVideoPath editing or extension.",
                self.display_name
            )));
        }
        if has_first_frame && !self.profile.supports_first_frame {
            return Err(MediaGenError::UnsupportedCapability(format!(
                "{} video generation does not support imagePath (first frame).",
                self.display_name
            )));
        }
        if has_last_frame && !self.profile.supports_last_frame {
            return Err(MediaGenError::UnsupportedCapability(format!(
                "{} video generation does not support lastFramePath.",
                self.display_name
            )));
        }
        if req.audio == Some(true) && !self.profile.supports_audio {
            return Err(MediaGenError::UnsupportedCapability(format!(
                "{} video generation does not support audio output.",
                self.display_name
            )));
        }
        if reference_count > usize::from(self.profile.max_reference_images) {
            return Err(MediaGenError::InvalidRequest(format!(
                "{} video accepts at most {} reference images (got {reference_count}).",
                self.display_name, self.profile.max_reference_images
            )));
        }
        if keyframe_count > 0 && self.profile.max_keyframes == 0 {
            return Err(MediaGenError::UnsupportedCapability(format!(
                "{} video generation does not support interior keyframes.",
                self.display_name
            )));
        }
        if keyframe_count > usize::from(self.profile.max_keyframes) {
            return Err(MediaGenError::InvalidRequest(format!(
                "{} video accepts at most {} keyframes (got {keyframe_count}).",
                self.display_name, self.profile.max_keyframes
            )));
        }
        if !self
            .profile
            .durations_seconds
            .contains(&req.duration_seconds)
        {
            return Err(MediaGenError::InvalidRequest(format!(
                "Duration {}s is not supported by '{}'.",
                req.duration_seconds, self.profile.model_id
            )));
        }
        if let Some(ar) = req.aspect_ratio.as_deref()
            && !self.profile.aspect_ratios.is_empty()
            && !self
                .profile
                .aspect_ratios
                .iter()
                .any(|allowed| allowed.eq_ignore_ascii_case(ar))
        {
            return Err(MediaGenError::InvalidRequest(format!(
                "Aspect ratio '{ar}' is not supported by '{}'.",
                self.profile.model_id
            )));
        }
        if let Some(res) = req.resolution.as_deref() {
            if !self.profile.resolutions.is_empty()
                && !self
                    .profile
                    .resolutions
                    .iter()
                    .any(|allowed| allowed.eq_ignore_ascii_case(res))
            {
                return Err(MediaGenError::InvalidRequest(format!(
                    "Resolution '{res}' is not supported by '{}'.",
                    self.profile.model_id
                )));
            }
            if let Some(cap) = self.profile.r2v_max_resolution
                && resolution_rank(res) > resolution_rank(cap)
            {
                let multi_frame =
                    self.caps_multi_frame_resolution && (has_last_frame || keyframe_count > 0);
                if reference_count > 0 || multi_frame {
                    return Err(MediaGenError::ParamConflict(format!(
                        "{} video caps resolution at {cap} when lastFramePath, keyframes, or referenceImages are used.",
                        self.display_name
                    )));
                }
            }
        }
        Ok(())
    }

    /// True when this backend can satisfy the requested options during `provider=auto` selection.
    pub fn supports_auto_request(&self, args: &MediaGenerateVideoArgs) -> bool {
        let has_source = args
            .source_video_path
            .as_deref()
            .map(str::trim)
            .is_some_and(|s| !s.is_empty());
        if has_source && !self.profile.supports_edit && !self.profile.supports_extend {
            return false;
        }
        let has_first = args
            .image_path
            .as_deref()
            .map(str::trim)
            .is_some_and(|s| !s.is_empty());
        if has_first && !self.profile.supports_first_frame {
            return false;
        }
        let has_last = args
            .last_frame_path
            .as_deref()
            .map(str::trim)
            .is_some_and(|s| !s.is_empty());
        if has_last && !self.profile.supports_last_frame {
            return false;
        }
        if args.audio == Some(true) && !self.profile.supports_audio {
            return false;
        }
        if args.reference_images.len() > usize::from(self.profile.max_reference_images) {
            return false;
        }
        if args.keyframes.len() > usize::from(self.profile.max_keyframes) {
            return false;
        }
        if let Some(d) = args.duration_seconds
            && !self.profile.durations_seconds.contains(&d)
        {
            return false;
        }
        if let Some(ar) = args
            .aspect_ratio
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            && !self.profile.aspect_ratios.is_empty()
            && !self
                .profile
                .aspect_ratios
                .iter()
                .any(|allowed| allowed.eq_ignore_ascii_case(ar))
        {
            return false;
        }
        if let Some(res) = args
            .resolution
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            if !self.profile.resolutions.is_empty()
                && !self
                    .profile
                    .resolutions
                    .iter()
                    .any(|allowed| allowed.eq_ignore_ascii_case(res))
            {
                return false;
            }
            if let Some(cap) = self.profile.r2v_max_resolution
                && resolution_rank(res) > resolution_rank(cap)
            {
                let multi_frame =
                    self.caps_multi_frame_resolution && (has_last || !args.keyframes.is_empty());
                if !args.reference_images.is_empty() || multi_frame {
                    return false;
                }
            }
        }
        true
    }
}

/// Execute a registered BYOS video backend with uniform pre-spawn validation, hard timeout
/// enforcement, and output byte ceiling checks derived from its [`ByosVideoBackendSpec`].
pub async fn execute_byos_video_backend(
    backend: &dyn ByosVideoBackend,
    req: &ValidatedVideoRequest,
    inputs: ByosVideoExecutionInputs<'_>,
    runner: &dyn ByosCliRunner,
    data_dir: &Path,
    runtime: &ByosRuntime,
    download_policy: DownloadPolicy,
) -> Result<ProviderMediaOutput, MediaGenError> {
    let spec = backend.spec();
    spec.validate_request_bounds(
        req,
        inputs.first_frame.is_some(),
        inputs.last_frame.is_some(),
        inputs.keyframes.len(),
        inputs.references.len(),
    )?;
    let timeout = Duration::from_secs(spec.max_exec_timeout_secs);
    let out = tokio::time::timeout(
        timeout,
        backend.run_video(req, inputs, runner, data_dir, runtime, download_policy),
    )
    .await
    .map_err(|_| {
        MediaGenError::Timeout(format!(
            "{} video generation exceeded its {}s execution budget.",
            spec.display_name, spec.max_exec_timeout_secs
        ))
    })??;
    if out.bytes.is_empty() || out.bytes.len() > spec.max_output_bytes {
        return Err(MediaGenError::Provider(format!(
            "{} returned video output outside its allowed size bounds (got {} bytes, max {}).",
            spec.display_name,
            out.bytes.len(),
            spec.max_output_bytes
        )));
    }
    Ok(out)
}

/// Built-in Grok CLI video backend adapter.
#[derive(Debug, Default)]
pub struct GrokCliVideoBackend;

#[async_trait]
impl ByosVideoBackend for GrokCliVideoBackend {
    fn spec(&self) -> &'static ByosVideoBackendSpec {
        &GROK_CLI_VIDEO_BACKEND_SPEC
    }

    async fn probe(
        &self,
        runner: &dyn ByosCliRunner,
        data_dir: &Path,
        runtime: &ByosRuntime,
    ) -> MediaCliAuthState {
        let launch = GrokCliLaunch::resolve(data_dir, runtime.grok_home.as_deref());
        grok_launch::probe(runner, &launch).await
    }

    async fn run_video(
        &self,
        req: &ValidatedVideoRequest,
        inputs: ByosVideoExecutionInputs<'_>,
        runner: &dyn ByosCliRunner,
        data_dir: &Path,
        runtime: &ByosRuntime,
        download_policy: DownloadPolicy,
    ) -> Result<ProviderMediaOutput, MediaGenError> {
        let launch = GrokCliLaunch::resolve(data_dir, runtime.grok_home.as_deref());
        grok_cli_video::run_video(
            req,
            inputs.first_frame,
            inputs.last_frame,
            inputs.keyframes,
            inputs.references,
            runner,
            &launch,
            download_policy,
        )
        .await
    }
}

/// Registry of video-capable BYOS CLI backends (defaults to built-in `grok_cli`).
pub struct ByosVideoRegistry {
    backends: Vec<Arc<dyn ByosVideoBackend>>,
}

impl Default for ByosVideoRegistry {
    fn default() -> Self {
        Self {
            backends: vec![Arc::new(GrokCliVideoBackend)],
        }
    }
}

static DEFAULT_BYOS_VIDEO_SPECS: &[&ByosVideoBackendSpec] = &[&GROK_CLI_VIDEO_BACKEND_SPEC];

impl ByosVideoRegistry {
    /// Static specs for the built-in video-capable BYOS CLI backends.
    pub fn default_specs() -> &'static [&'static ByosVideoBackendSpec] {
        DEFAULT_BYOS_VIDEO_SPECS
    }

    /// Register an additional video-capable BYOS CLI backend after validating its bounds.
    pub fn with_backend(
        mut self,
        backend: Arc<dyn ByosVideoBackend>,
    ) -> Result<Self, MediaGenError> {
        let spec = backend.spec();
        spec.validate_spec()?;
        if self.find_by_provider(spec.provider).is_some() {
            return Err(MediaGenError::InvalidRequest(format!(
                "BYOS video backend provider '{}' is already registered.",
                spec.provider
            )));
        }
        if self.find_by_model(spec.profile.model_id).is_some()
            || find_model(spec.profile.model_id).is_some()
        {
            return Err(MediaGenError::InvalidRequest(format!(
                "BYOS video backend model '{}' is already registered.",
                spec.profile.model_id
            )));
        }
        self.backends.push(backend);
        Ok(self)
    }

    pub fn backends(&self) -> &[Arc<dyn ByosVideoBackend>] {
        &self.backends
    }

    pub fn specs(&self) -> Vec<&'static ByosVideoBackendSpec> {
        self.backends.iter().map(|b| b.spec()).collect()
    }

    pub fn find_by_provider(&self, provider: &str) -> Option<&Arc<dyn ByosVideoBackend>> {
        self.backends
            .iter()
            .find(|b| b.spec().provider.eq_ignore_ascii_case(provider))
    }

    pub fn find_by_model(&self, model_id: &str) -> Option<&Arc<dyn ByosVideoBackend>> {
        self.backends
            .iter()
            .find(|b| b.spec().profile.model_id.eq_ignore_ascii_case(model_id))
    }

    /// Advertise structured capability and readiness status for every registered BYOS video backend.
    pub fn advertise_capabilities(
        &self,
        auth_for: impl Fn(&str) -> MediaCliAuthState,
        prefs: &MediaProviderPrefs,
    ) -> Vec<ByosVideoBackendStatus> {
        self.backends
            .iter()
            .map(|b| {
                let spec = b.spec();
                spec.status(auth_for(spec.provider), prefs.is_enabled(spec.provider))
            })
            .collect()
    }
}

/// True for the three built-in CLI providers already probed by [`crate::byos::probe`].
pub(crate) fn is_builtin_cli_provider(provider: &str) -> bool {
    provider.eq_ignore_ascii_case(CODEX_CLI_PROVIDER)
        || provider.eq_ignore_ascii_case(ANTIGRAVITY_CLI_PROVIDER)
        || provider.eq_ignore_ascii_case(GROK_CLI_PROVIDER)
}

pub(crate) fn unsupported_video_cli_error(specs: &[&ByosVideoBackendSpec]) -> MediaGenError {
    if specs.is_empty() {
        return MediaGenError::UnsupportedCapability(
            "Video generation is supported via official BYOK providers ('xai', 'google').".into(),
        );
    }
    let names: Vec<String> = specs.iter().map(|s| format!("'{}'", s.provider)).collect();
    MediaGenError::UnsupportedCapability(format!(
        "Video generation is supported via official BYOK providers ('xai', 'google') or signed-in {}.",
        names.join(", ")
    ))
}

pub(crate) fn resolution_rank(res: &str) -> u32 {
    match res.trim().to_ascii_lowercase().as_str() {
        "360p" => 360,
        "480p" => 480,
        "720p" => 720,
        "1080p" => 1080,
        "4k" => 2160,
        _ => 0,
    }
}

#[cfg(test)]
#[path = "video_backend_tests.rs"]
mod tests;
