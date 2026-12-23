//! Top-level `MediaGenService`: orchestrates BYOK validation, secret resolution,
//! input admission, vendor calls, blob persistence, and optional workspace save-path writes.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use goat2_contracts::{
    MEDIA_GENERATED_IMAGE_MAX_BYTES, MEDIA_GENERATED_VIDEO_MAX_BYTES, MediaCapabilitiesResponse,
    MediaEditImageArgs, MediaGenerateImageArgs, MediaGenerateVideoArgs, MediaGenerationResult,
    MediaKind, MediaOperation, MediaProviderCircuitState, MediaProviderCircuitStatus,
    MediaSaveOutputResult, RuntimeMode, SecretPlaintext, SecretScope, ThreadId,
};
use goat2_host_assets::assets::AssetService;
use goat2_host_secrets::{CreateManagedSecretInput, ManagedSecretsVault, system_clock};
use serde_json::json;
use tokio::sync::Semaphore;

use crate::byos::antigravity_cli::{self, ANTIGRAVITY_CLI_PROVIDER};
use crate::byos::codex_cli::{self, CODEX_CLI_PROVIDER};
use crate::byos::grok_cli::{self, GROK_CLI_PROVIDER};
use crate::byos::grok_cli_video;
use crate::byos::grok_launch::GrokCliLaunch;
use crate::byos::probe::{ByosRuntime, LiveProbeCache, merge_capabilities_with_circuits};
use crate::capabilities::{
    SECRET_GEMINI_API_KEY, SECRET_OPENAI_API_KEY, SECRET_VERTEX_ACCESS_TOKEN,
    SECRET_VERTEX_LOCATION, SECRET_VERTEX_PROJECT, SECRET_XAI_API_KEY, build_capabilities,
};
use crate::circuit_breaker::{ByokCircuitBreaker, ByokCircuitSnapshot};
use crate::error::MediaGenError;
use crate::idempotency::{Begin, IdempotencyCache};
use crate::imaging;
use crate::inputs::{InputRoots, read_image_input, read_video_input};
use crate::provider_prefs::{load_prefs, update_prefs};
use crate::providers::{ProviderEndpoints, google, openai, xai};
use crate::save_path::{SavePathPolicy, validate_output_path, write_output_atomic};
use crate::validate::{
    ValidatedImageRequest, validate_edit_image_live_with_circuit,
    validate_generate_image_live_with_circuit, validate_generate_video_live_with_circuit,
};

#[path = "service_persist.rs"]
mod persist;

pub(crate) const MAX_CONCURRENT_IMAGE_JOBS: usize = 4;
const MAX_CONCURRENT_VIDEO_JOBS: usize = 2;

/// Validate that a `ThreadId` is a safe single path segment (matches `AssetService` confinement).
pub fn validate_thread_id(thread_id: &ThreadId) -> Result<(), MediaGenError> {
    let raw = thread_id.as_str();
    if raw.is_empty()
        || raw.len() > 128
        || raw.starts_with('.')
        || raw.contains("..")
        || !raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
    {
        return Err(MediaGenError::InvalidRequest(
            "Invalid threadId: must be a safe single identifier.".into(),
        ));
    }
    Ok(())
}

#[derive(Clone)]
struct SharedMediaRuntime {
    image_slots: Arc<Semaphore>,
    video_slots: Arc<Semaphore>,
    idempotency: Arc<IdempotencyCache>,
    live_probe_cache: Arc<LiveProbeCache>,
    circuit_breaker: ByokCircuitBreaker,
}

static SHARED_RUNTIMES: OnceLock<Mutex<HashMap<PathBuf, SharedMediaRuntime>>> = OnceLock::new();

fn shared_runtime_for(data_dir: &Path) -> SharedMediaRuntime {
    let key = std::fs::canonicalize(data_dir).unwrap_or_else(|_| data_dir.to_path_buf());
    let map = SHARED_RUNTIMES.get_or_init(|| Mutex::new(HashMap::new()));
    let mut guard = map.lock().unwrap_or_else(|p| p.into_inner());
    guard
        .entry(key)
        .or_insert_with(|| SharedMediaRuntime {
            image_slots: Arc::new(Semaphore::new(MAX_CONCURRENT_IMAGE_JOBS)),
            video_slots: Arc::new(Semaphore::new(MAX_CONCURRENT_VIDEO_JOBS)),
            idempotency: Arc::new(IdempotencyCache::default()),
            live_probe_cache: Arc::new(LiveProbeCache::default()),
            circuit_breaker: ByokCircuitBreaker::default(),
        })
        .clone()
}

/// Whether what the calling chat holds may go to a receiver: a provider instance or a reserved
/// media id. An agent's call carries one. A person's own request in the Studio carries none.
#[derive(Clone)]
pub struct MediaReceiverCheck(pub Arc<dyn Fn(&str) -> bool + Send + Sync>);

impl std::fmt::Debug for MediaReceiverCheck {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("MediaReceiverCheck")
    }
}

/// Caller context provided by `McpHost` or `WsHost` for each media operation.
#[derive(Debug, Clone)]
pub struct MediaExecutionContext {
    pub thread_id: Option<ThreadId>,
    pub workspace_root: Option<PathBuf>,
    pub runtime_mode: RuntimeMode,
    pub is_plan_mode: bool,
    pub is_phone_caller: bool,
    pub may_receive: Option<MediaReceiverCheck>,
}

impl MediaExecutionContext {
    /// Called right before the prompt and pictures go out.
    fn check_receiver(&self, provider: &str) -> Result<(), MediaGenError> {
        let receiver = match provider {
            "openai" => "media-gen:openai",
            "google" => "media-gen:gemini",
            "xai" => "media-gen:xai",
            CODEX_CLI_PROVIDER => "codex",
            ANTIGRAVITY_CLI_PROVIDER => "antigravity",
            GROK_CLI_PROVIDER => "grok",
            // A route without a known sign-in (Vertex): refused for such a chat.
            other => other,
        };
        match &self.may_receive {
            Some(check) if !(check.0)(receiver) => Err(MediaGenError::WorkspaceData),
            _ => Ok(()),
        }
    }
}

/// Layer 2 host service for official BYOK and BYOS CLI media generation.
pub struct MediaGenService {
    assets: Arc<AssetService>,
    data_dir: PathBuf,
    endpoints: ProviderEndpoints,
    allow_env_fallback: bool,
    byos_runtime: ByosRuntime,
    image_slots: Arc<Semaphore>,
    video_slots: Arc<Semaphore>,
    idempotency: Arc<IdempotencyCache>,
    live_probe_cache: Arc<LiveProbeCache>,
    circuit_breaker: ByokCircuitBreaker,
}

impl MediaGenService {
    pub fn new(assets: Arc<AssetService>, data_dir: PathBuf) -> Self {
        let rt = shared_runtime_for(&data_dir);
        Self {
            assets,
            data_dir,
            endpoints: ProviderEndpoints::default(),
            allow_env_fallback: true,
            byos_runtime: ByosRuntime::default(),
            image_slots: rt.image_slots,
            video_slots: rt.video_slots,
            idempotency: rt.idempotency,
            live_probe_cache: rt.live_probe_cache,
            circuit_breaker: rt.circuit_breaker,
        }
    }

    /// Construct with custom endpoints (used by offline mock BYOK HTTP tests; disables live host CLI probes).
    pub fn with_endpoints(
        assets: Arc<AssetService>,
        data_dir: PathBuf,
        endpoints: ProviderEndpoints,
        allow_env_fallback: bool,
    ) -> Self {
        Self::with_byos_runtime(
            assets,
            data_dir,
            endpoints,
            allow_env_fallback,
            ByosRuntime::disabled_for_tests(),
        )
    }

    /// Construct with injected [ByosRuntime] (mock CLI runner and isolated homes).
    pub fn with_byos_runtime(
        assets: Arc<AssetService>,
        data_dir: PathBuf,
        endpoints: ProviderEndpoints,
        allow_env_fallback: bool,
        byos_runtime: ByosRuntime,
    ) -> Self {
        let rt = shared_runtime_for(&data_dir);
        Self {
            assets,
            data_dir,
            endpoints,
            allow_env_fallback,
            byos_runtime,
            image_slots: rt.image_slots,
            video_slots: rt.video_slots,
            idempotency: rt.idempotency,
            live_probe_cache: rt.live_probe_cache,
            circuit_breaker: rt.circuit_breaker,
        }
    }

    /// Override the BYOK circuit breaker instance (used by deterministic tests and custom cooldowns).
    pub fn with_circuit_breaker(mut self, breaker: ByokCircuitBreaker) -> Self {
        self.circuit_breaker = breaker;
        self
    }

    /// Inspect one BYOK provider's live circuit breaker state.
    pub fn circuit_snapshot(&self, provider: &str) -> Option<MediaProviderCircuitStatus> {
        self.circuit_breaker.snapshot(provider)
    }

    /// Inspect all tracked BYOK provider circuits.
    pub fn circuit_snapshots(&self) -> Vec<ByokCircuitSnapshot> {
        self.circuit_breaker.snapshots()
    }

    /// Immediately reset a BYOK provider's circuit breaker to clean `Closed`.
    pub fn reset_provider_circuit(&self, provider: &str) {
        self.circuit_breaker.reset(provider);
    }

    /// Return the static BYOK capability catalog annotated with secret readiness.
    pub fn capabilities(&self) -> MediaCapabilitiesResponse {
        build_capabilities(|name| self.has_allowlisted_secret(name))
    }

    /// Return the live capability catalog across BYOK Vault and signed-in BYOS CLIs,
    /// filtered by persisted ON/OFF provider preferences (15s single-flight cache).
    pub async fn capabilities_live(&self) -> MediaCapabilitiesResponse {
        let live = self
            .live_probe_cache
            .get_or_probe(&self.byos_runtime, &self.data_dir)
            .await;
        let prefs = load_prefs(&self.data_dir);
        merge_capabilities_with_circuits(
            |name| self.has_allowlisted_secret(name),
            |name| self.has_vault_secret(name),
            &live,
            &prefs,
            |provider| {
                self.circuit_breaker.snapshot(provider).filter(|status| {
                    status.state != MediaProviderCircuitState::Closed || status.failure_count > 0
                })
            },
        )
    }

    /// Invalidate the shared 15s live capability cache immediately.
    pub async fn invalidate_live_capabilities_cache(&self) {
        self.live_probe_cache.invalidate().await;
    }

    /// Toggle an allowlisted media provider ON or OFF (serialized read-modify-write) and return updated live capabilities.
    pub async fn set_provider_enabled(
        &self,
        provider: &str,
        enabled: bool,
    ) -> Result<MediaCapabilitiesResponse, MediaGenError> {
        update_prefs(&self.data_dir, |prefs| prefs.set_enabled(provider, enabled))?;
        self.circuit_breaker.reset(provider);
        Ok(self.capabilities_live().await)
    }

    /// Store or rotate a BYOK API key strictly in `ManagedSecretsVault` under the hardcoded
    /// allowlisted secret name for `provider` (`openai`, `google`, `xai`) and return updated live
    /// capabilities (never returning plaintext, and never silently overriding an explicit OFF
    /// provider preference — single-store atomic mutation with zero dual-file crash window).
    pub async fn set_provider_api_key(
        &self,
        provider: &str,
        raw_api_key: &str,
    ) -> Result<MediaCapabilitiesResponse, MediaGenError> {
        let (_, secret_name, domain) = byok_key_spec(provider)?;
        let trimmed = raw_api_key.trim();
        if trimmed.is_empty() {
            return Err(MediaGenError::InvalidRequest(
                "API key cannot be empty.".into(),
            ));
        }
        let vault = ManagedSecretsVault::open(self.data_dir.join("secrets"), system_clock())
            .map_err(|_| MediaGenError::Storage("Could not open host secrets vault.".into()))?;
        let entries = vault
            .list()
            .map_err(|_| MediaGenError::Storage("Could not list host secrets vault.".into()))?;
        let value = SecretPlaintext::new(trimmed.to_owned());
        if let Some(existing) = entries
            .iter()
            .find(|e| e.name.eq_ignore_ascii_case(secret_name))
        {
            vault.rotate(&existing.id, value).map_err(|_| {
                MediaGenError::Storage("Could not update API key in host secrets vault.".into())
            })?;
        } else {
            vault
                .create(CreateManagedSecretInput {
                    name: secret_name.to_owned(),
                    scope: SecretScope::Global,
                    domain: Some(domain.to_owned()),
                    description: Some("Media Studio API key".to_owned()),
                    value,
                })
                .map_err(|_| {
                    MediaGenError::Storage("Could not save API key in host secrets vault.".into())
                })?;
        }
        self.circuit_breaker.reset(provider);
        Ok(self.capabilities_live().await)
    }

    /// Revoke the stored BYOK API key for `provider` (`openai`, `google`, `xai`) from
    /// `ManagedSecretsVault` (idempotent if absent) and return updated live capabilities.
    pub async fn delete_provider_api_key(
        &self,
        provider: &str,
    ) -> Result<MediaCapabilitiesResponse, MediaGenError> {
        let (_, secret_name, _) = byok_key_spec(provider)?;
        let vault = ManagedSecretsVault::open(self.data_dir.join("secrets"), system_clock())
            .map_err(|_| MediaGenError::Storage("Could not open host secrets vault.".into()))?;
        let entries = vault
            .list()
            .map_err(|_| MediaGenError::Storage("Could not list host secrets vault.".into()))?;
        if let Some(existing) = entries
            .iter()
            .find(|e| e.name.eq_ignore_ascii_case(secret_name))
        {
            vault.revoke(&existing.id).map_err(|_| {
                MediaGenError::Storage("Could not remove API key from host secrets vault.".into())
            })?;
        }
        self.circuit_breaker.reset(provider);
        Ok(self.capabilities_live().await)
    }

    fn enforce_pre_spawn_guards(
        ctx: &MediaExecutionContext,
        output_path: Option<&str>,
    ) -> Result<(), MediaGenError> {
        if let Some(thread_id) = &ctx.thread_id {
            validate_thread_id(thread_id)?;
        }
        if ctx.is_plan_mode {
            return Err(MediaGenError::PathDenied(
                "Media generation is blocked in Plan mode.".into(),
            ));
        }
        if ctx.thread_id.is_none() && output_path.is_some() {
            return Err(MediaGenError::PathDenied(
                "Studio cannot save to an arbitrary path.".into(),
            ));
        }
        Ok(())
    }

    /// Generate an image via official BYOK or BYOS CLI routes and persist it.
    pub async fn generate_image(
        &self,
        ctx: &MediaExecutionContext,
        args: &MediaGenerateImageArgs,
    ) -> Result<MediaGenerationResult, MediaGenError> {
        Self::enforce_pre_spawn_guards(ctx, args.output_path.as_deref())?;
        let policy = self.save_policy(ctx);
        let live = self
            .live_probe_cache
            .get_or_probe(&self.byos_runtime, &self.data_dir)
            .await;
        let prefs = load_prefs(&self.data_dir);
        let validated = validate_generate_image_live_with_circuit(
            args,
            &policy,
            |name| self.has_allowlisted_secret(name),
            &live,
            &prefs,
            |prov| self.circuit_breaker.is_open(prov),
        )?;
        self.execute_image(
            ctx,
            validated,
            MediaOperation::GenerateImage,
            args.client_request_id.as_deref(),
            &json!(args),
        )
        .await
    }

    /// Edit an image via official BYOK or BYOS CLI routes and persist it.
    pub async fn edit_image(
        &self,
        ctx: &MediaExecutionContext,
        args: &MediaEditImageArgs,
    ) -> Result<MediaGenerationResult, MediaGenError> {
        Self::enforce_pre_spawn_guards(ctx, args.output_path.as_deref())?;
        let policy = self.save_policy(ctx);
        let live = self
            .live_probe_cache
            .get_or_probe(&self.byos_runtime, &self.data_dir)
            .await;
        let prefs = load_prefs(&self.data_dir);
        let validated = validate_edit_image_live_with_circuit(
            args,
            &policy,
            |name| self.has_allowlisted_secret(name),
            &live,
            &prefs,
            |prov| self.circuit_breaker.is_open(prov),
        )?;
        self.execute_image(
            ctx,
            validated,
            MediaOperation::EditImage,
            args.client_request_id.as_deref(),
            &json!(args),
        )
        .await
    }

    /// Generate or edit a video via official BYOK APIs or signed-in Grok CLI and persist it into
    /// thread blobs (+ optional `output_path`).
    pub async fn generate_video(
        &self,
        ctx: &MediaExecutionContext,
        args: &MediaGenerateVideoArgs,
    ) -> Result<MediaGenerationResult, MediaGenError> {
        Self::enforce_pre_spawn_guards(ctx, args.output_path.as_deref())?;
        let policy = self.save_policy(ctx);
        let live = self
            .live_probe_cache
            .get_or_probe(&self.byos_runtime, &self.data_dir)
            .await;
        let prefs = load_prefs(&self.data_dir);
        let validated = validate_generate_video_live_with_circuit(
            args,
            &policy,
            |name| self.has_allowlisted_secret(name),
            &live,
            &prefs,
            |prov| self.circuit_breaker.is_open(prov),
        )?;

        let cache_key = args
            .client_request_id
            .as_deref()
            .filter(|k| !k.trim().is_empty())
            .map(|k| {
                format!(
                    "{}:generate_video:{}",
                    ctx.thread_id.as_ref().map_or_else(
                        || "studio".to_owned(),
                        |id| format!("thread:{}", id.as_str())
                    ),
                    k.trim()
                )
            });
        let fingerprint = IdempotencyCache::fingerprint(&json!(args));
        let reservation = if let Some(key) = &cache_key {
            match self.idempotency.begin(key, &fingerprint).await? {
                Begin::Cached(result) => return Ok(*result),
                Begin::Reserved(guard) => Some(guard),
            }
        } else {
            None
        };

        let roots = self.input_roots(ctx);
        let first_frame = match &validated.image_path {
            Some(p) => Some(read_image_input(
                p,
                &roots,
                MEDIA_GENERATED_IMAGE_MAX_BYTES,
            )?),
            None => None,
        };
        let last_frame = match &validated.last_frame_path {
            Some(p) => Some(read_image_input(
                p,
                &roots,
                MEDIA_GENERATED_IMAGE_MAX_BYTES,
            )?),
            None => None,
        };
        let mut keyframes = Vec::with_capacity(validated.keyframes.len());
        for (ts, path) in &validated.keyframes {
            keyframes.push((
                *ts,
                read_image_input(path, &roots, MEDIA_GENERATED_IMAGE_MAX_BYTES)?,
            ));
        }
        let mut references = Vec::with_capacity(validated.reference_images.len());
        for path in &validated.reference_images {
            references.push(read_image_input(
                path,
                &roots,
                MEDIA_GENERATED_IMAGE_MAX_BYTES,
            )?);
        }
        let source_video = match &validated.source_video_path {
            Some(p) => Some(read_video_input(
                p,
                &roots,
                MEDIA_GENERATED_VIDEO_MAX_BYTES,
            )?),
            None => None,
        };

        let _permit = self
            .video_slots
            .acquire()
            .await
            .map_err(|_| MediaGenError::Cancelled("Media service is shutting down.".into()))?;

        // A retry of a request whose output was generated but not stored reuses that output.
        let recovered = cache_key
            .as_deref()
            .and_then(|key| self.idempotency.take_output(key, &fingerprint));
        let output = if let Some(output) = recovered {
            output
        } else {
            let vertex = validated.profile.model_id.starts_with("veo-");
            ctx.check_receiver(if vertex {
                "vertex"
            } else {
                validated.profile.provider
            })?;
            match validated.profile.provider {
                "xai" => {
                    let key = self.require_secret(SECRET_XAI_API_KEY)?;
                    let permit = self
                        .circuit_breaker
                        .acquire("xai")
                        .map_err(|open| MediaGenError::CircuitOpen(Box::new(open)))?;
                    match xai::run_video(
                        &validated,
                        first_frame.as_ref(),
                        last_frame.as_ref(),
                        &keyframes,
                        &references,
                        source_video.as_ref(),
                        &key,
                        &self.endpoints,
                    )
                    .await
                    {
                        Ok(out) => {
                            permit.record_success();
                            out
                        }
                        Err(err) => {
                            if err.trips_byok_circuit() {
                                permit.record_failure(err.code(), &err.safe_message());
                            } else {
                                permit.release_neutral();
                            }
                            return Err(err);
                        }
                    }
                }
                "google" if validated.profile.model_id.starts_with("veo-") => {
                    let token = self.require_secret(SECRET_VERTEX_ACCESS_TOKEN)?;
                    let project = self.require_secret(SECRET_VERTEX_PROJECT)?;
                    let location = self
                        .read_allowlisted_secret(SECRET_VERTEX_LOCATION)
                        .map(|s| s.as_str().to_owned())
                        .unwrap_or_else(|| "us-central1".to_owned());
                    let permit = self
                        .circuit_breaker
                        .acquire("google")
                        .map_err(|open| MediaGenError::CircuitOpen(Box::new(open)))?;
                    match google::run_video_vertex_veo(
                        &validated,
                        first_frame.as_ref(),
                        last_frame.as_ref(),
                        &token,
                        project.as_str(),
                        &location,
                        &self.endpoints,
                    )
                    .await
                    {
                        Ok(out) => {
                            permit.record_success();
                            out
                        }
                        Err(err) => {
                            if err.trips_byok_circuit() {
                                permit.record_failure(err.code(), &err.safe_message());
                            } else {
                                permit.release_neutral();
                            }
                            return Err(err);
                        }
                    }
                }
                "google" => {
                    let key = self.require_secret(SECRET_GEMINI_API_KEY)?;
                    let permit = self
                        .circuit_breaker
                        .acquire("google")
                        .map_err(|open| MediaGenError::CircuitOpen(Box::new(open)))?;
                    match google::run_video_omni(
                        &validated,
                        first_frame.as_ref(),
                        last_frame.as_ref(),
                        &references,
                        source_video.as_ref(),
                        &key,
                        &self.endpoints,
                    )
                    .await
                    {
                        Ok(out) => {
                            permit.record_success();
                            out
                        }
                        Err(err) => {
                            if err.trips_byok_circuit() {
                                permit.record_failure(err.code(), &err.safe_message());
                            } else {
                                permit.release_neutral();
                            }
                            return Err(err);
                        }
                    }
                }
                GROK_CLI_PROVIDER => {
                    match grok_cli_video::run_video(
                        &validated,
                        first_frame.as_ref(),
                        last_frame.as_ref(),
                        &keyframes,
                        &references,
                        self.byos_runtime.cli_runner.as_ref(),
                        &GrokCliLaunch::resolve(
                            &self.data_dir,
                            self.byos_runtime.grok_home.as_deref(),
                        ),
                        self.endpoints.download_policy,
                    )
                    .await
                    {
                        Ok(out) => out,
                        Err(err) => {
                            if matches!(
                                err,
                                MediaGenError::AuthMissing(_) | MediaGenError::Provider(_)
                            ) {
                                self.invalidate_live_capabilities_cache().await;
                            }
                            return Err(err);
                        }
                    }
                }
                other => {
                    return Err(MediaGenError::UnsupportedCapability(format!(
                        "Provider '{other}' does not support video generation."
                    )));
                }
            }
        };

        let op = if source_video.is_some() {
            MediaOperation::EditVideo
        } else {
            MediaOperation::GenerateVideo
        };
        let stash = cache_key.as_ref().map(|_| output.clone());
        let result = match self.persist_output(
            ctx,
            MediaKind::Video,
            op,
            validated.profile.provider,
            validated.profile.model_id,
            &validated.prompt,
            validated.aspect_ratio.clone(),
            references.len() as u32,
            keyframes.len() as u32,
            None,
            validated.output_path.as_deref(),
            validated.image_path.as_deref(),
            output,
        ) {
            Ok(result) => result,
            Err(err) => {
                if let (Some(key), Some(output)) = (cache_key.as_deref(), stash) {
                    self.idempotency.stash_output(key, &fingerprint, output);
                }
                return Err(err);
            }
        };
        if let Some(guard) = reservation {
            guard.complete(result.clone());
        }
        Ok(result)
    }

    /// Save an already-generated thread media blob (`attachment_id`) to a validated `output_path`.
    pub fn save_output_to_path(
        &self,
        ctx: &MediaExecutionContext,
        attachment_id: &str,
        raw_output_path: &str,
    ) -> Result<MediaSaveOutputResult, MediaGenError> {
        let thread_id = ctx.thread_id.as_ref().ok_or_else(|| {
            MediaGenError::InvalidRequest(
                "Studio outputs cannot be saved through this route.".into(),
            )
        })?;
        validate_thread_id(thread_id)?;
        let policy = self.save_policy(ctx);
        let dest = validate_output_path(raw_output_path, &policy)?;
        let bytes = self
            .assets
            .read_generated_media_blob(thread_id, attachment_id)
            .map_err(|_| MediaGenError::Storage("Generated media blob was not found.".into()))?;
        let (size_bytes, sha256) =
            write_output_atomic(&dest, &bytes, ctx.workspace_root.as_deref())?;
        Ok(MediaSaveOutputResult {
            saved_path: dest.display().to_string(),
            size_bytes,
            sha256,
        })
    }

    async fn execute_image(
        &self,
        ctx: &MediaExecutionContext,
        validated: ValidatedImageRequest,
        operation: MediaOperation,
        client_request_id: Option<&str>,
        raw_payload: &serde_json::Value,
    ) -> Result<MediaGenerationResult, MediaGenError> {
        let cache_key = client_request_id.filter(|k| !k.trim().is_empty()).map(|k| {
            format!(
                "{}:{}:{}",
                ctx.thread_id.as_ref().map_or_else(
                    || "studio".to_owned(),
                    |id| format!("thread:{}", id.as_str())
                ),
                operation.as_str(),
                k.trim()
            )
        });
        let fingerprint = IdempotencyCache::fingerprint(raw_payload);
        let reservation = if let Some(key) = &cache_key {
            match self.idempotency.begin(key, &fingerprint).await? {
                Begin::Cached(result) => return Ok(*result),
                Begin::Reserved(guard) => Some(guard),
            }
        } else {
            None
        };

        let roots = self.input_roots(ctx);
        let mut references = Vec::with_capacity(validated.reference_images.len());
        for path in &validated.reference_images {
            references.push(read_image_input(
                path,
                &roots,
                MEDIA_GENERATED_IMAGE_MAX_BYTES,
            )?);
        }
        let mask = match &validated.mask_path {
            Some(p) => Some(read_image_input(
                p,
                &roots,
                MEDIA_GENERATED_IMAGE_MAX_BYTES,
            )?),
            None => None,
        };

        let _permit = self
            .image_slots
            .acquire()
            .await
            .map_err(|_| MediaGenError::Cancelled("Media service is shutting down.".into()))?;

        // A retry of a request whose output was generated but not stored reuses that output.
        let recovered = cache_key
            .as_deref()
            .and_then(|key| self.idempotency.take_output(key, &fingerprint));
        let output = if let Some(output) = recovered {
            output
        } else {
            ctx.check_receiver(&validated.provider)?;
            let mut byok_permit = None;
            let outcome = match validated.provider.as_str() {
                "openai" => {
                    let key = self.require_secret(SECRET_OPENAI_API_KEY)?;
                    byok_permit = Some(
                        self.circuit_breaker
                            .acquire("openai")
                            .map_err(|open| MediaGenError::CircuitOpen(Box::new(open)))?,
                    );
                    openai::run_image(
                        &validated,
                        &references,
                        mask.as_ref(),
                        &key,
                        &self.endpoints,
                    )
                    .await
                }
                "google" => {
                    let key = self.require_secret(SECRET_GEMINI_API_KEY)?;
                    byok_permit = Some(
                        self.circuit_breaker
                            .acquire("google")
                            .map_err(|open| MediaGenError::CircuitOpen(Box::new(open)))?,
                    );
                    google::run_image(
                        &validated,
                        &references,
                        mask.as_ref(),
                        &key,
                        &self.endpoints,
                    )
                    .await
                }
                "xai" => {
                    let key = self.require_secret(SECRET_XAI_API_KEY)?;
                    byok_permit = Some(
                        self.circuit_breaker
                            .acquire("xai")
                            .map_err(|open| MediaGenError::CircuitOpen(Box::new(open)))?,
                    );
                    xai::run_image(&validated, &references, &key, &self.endpoints).await
                }
                CODEX_CLI_PROVIDER => {
                    codex_cli::run_image(
                        &validated,
                        &references,
                        self.byos_runtime.cli_runner.as_ref(),
                        self.byos_runtime.codex_home.as_deref(),
                    )
                    .await
                }
                ANTIGRAVITY_CLI_PROVIDER => {
                    antigravity_cli::run_image(
                        &validated,
                        &references,
                        self.byos_runtime.cli_runner.as_ref(),
                        self.byos_runtime.agy_brain_dir.as_deref(),
                    )
                    .await
                }
                GROK_CLI_PROVIDER => {
                    grok_cli::run_image(
                        &validated,
                        &references,
                        self.byos_runtime.cli_runner.as_ref(),
                        &GrokCliLaunch::resolve(
                            &self.data_dir,
                            self.byos_runtime.grok_home.as_deref(),
                        ),
                    )
                    .await
                }
                other => Err(MediaGenError::UnsupportedCapability(format!(
                    "Unsupported image provider '{other}'."
                ))),
            };
            match outcome {
                Ok(out) => {
                    if let Some(permit) = byok_permit {
                        permit.record_success();
                    }
                    out
                }
                Err(err) => {
                    if let Some(permit) = byok_permit {
                        if err.trips_byok_circuit() {
                            permit.record_failure(err.code(), &err.safe_message());
                        } else {
                            permit.release_neutral();
                        }
                    }
                    // Execution-time revalidation: invalidate cached live probes immediately if
                    // a live CLI route fails auth or availability.
                    if matches!(
                        validated.provider.as_str(),
                        CODEX_CLI_PROVIDER | ANTIGRAVITY_CLI_PROVIDER | GROK_CLI_PROVIDER
                    ) && matches!(
                        err,
                        MediaGenError::AuthMissing(_) | MediaGenError::Provider(_)
                    ) {
                        self.invalidate_live_capabilities_cache().await;
                    }
                    return Err(err);
                }
            }
        };

        let verified_transparent = if validated.transparent_background {
            Some(imaging::verify_alpha(&output.bytes).unwrap_or(false))
        } else {
            None
        };

        let stash = cache_key.as_ref().map(|_| output.clone());
        let result = match self.persist_output(
            ctx,
            MediaKind::Image,
            operation,
            &validated.provider,
            &validated.model_id,
            &validated.prompt,
            validated.aspect_ratio.clone(),
            references.len() as u32,
            0,
            verified_transparent,
            validated.output_path.as_deref(),
            validated
                .reference_images
                .first()
                .map(String::as_str)
                .or(validated.mask_path.as_deref()),
            output,
        ) {
            Ok(result) => result,
            Err(err) => {
                if let (Some(key), Some(output)) = (cache_key.as_deref(), stash) {
                    self.idempotency.stash_output(key, &fingerprint, output);
                }
                return Err(err);
            }
        };
        if let Some(guard) = reservation {
            guard.complete(result.clone());
        }
        Ok(result)
    }

    fn save_policy(&self, ctx: &MediaExecutionContext) -> SavePathPolicy {
        SavePathPolicy {
            workspace_root: ctx.workspace_root.clone(),
            data_dir: Some(self.data_dir.clone()),
            runtime_mode: ctx.runtime_mode.clone(),
            is_plan_mode: ctx.is_plan_mode,
            is_phone_caller: ctx.is_phone_caller,
        }
    }

    fn input_roots(&self, ctx: &MediaExecutionContext) -> InputRoots {
        let thread_blobs_dir = ctx.thread_id.as_ref().and_then(|thread_id| {
            validate_thread_id(thread_id).ok().map(|_| {
                self.data_dir
                    .join("threads")
                    .join(thread_id.as_str())
                    .join("blobs")
            })
        });
        InputRoots {
            workspace_root: ctx.thread_id.as_ref().and(ctx.workspace_root.clone()),
            thread_blobs_dir,
            data_dir: Some(self.data_dir.clone()),
        }
    }

    fn is_allowlisted_secret(name: &str) -> bool {
        matches!(
            name,
            SECRET_OPENAI_API_KEY
                | SECRET_GEMINI_API_KEY
                | SECRET_XAI_API_KEY
                | SECRET_VERTEX_ACCESS_TOKEN
                | SECRET_VERTEX_PROJECT
                | SECRET_VERTEX_LOCATION
        )
    }

    fn has_vault_secret(&self, name: &str) -> bool {
        if !Self::is_allowlisted_secret(name) {
            return false;
        }
        ManagedSecretsVault::open(self.data_dir.join("secrets"), system_clock())
            .ok()
            .and_then(|vault| vault.has_secret_by_name(name).ok())
            .unwrap_or(false)
    }

    fn has_allowlisted_secret(&self, name: &str) -> bool {
        if !Self::is_allowlisted_secret(name) {
            return false;
        }
        if self.has_vault_secret(name) {
            return true;
        }
        self.allow_env_fallback
            && std::env::var(name)
                .ok()
                .is_some_and(|v| !v.trim().is_empty())
    }

    fn read_allowlisted_secret(&self, name: &str) -> Option<SecretPlaintext> {
        if !Self::is_allowlisted_secret(name) {
            return None;
        }
        if let Ok(vault) = ManagedSecretsVault::open(self.data_dir.join("secrets"), system_clock())
            && let Ok(Some(val)) = vault.read_secret_value_by_name(name)
        {
            return Some(val);
        }
        if self.allow_env_fallback
            && let Ok(val) = std::env::var(name)
            && !val.trim().is_empty()
        {
            return Some(SecretPlaintext::new(val.trim().to_owned()));
        }
        None
    }

    fn require_secret(&self, name: &str) -> Result<SecretPlaintext, MediaGenError> {
        self.read_allowlisted_secret(name).ok_or_else(|| {
            MediaGenError::AuthMissing(format!(
                "Missing required API key '{name}'. Add it in Media Studio or Settings > Secrets."
            ))
        })
    }
}

fn byok_key_spec(
    provider: &str,
) -> Result<(&'static str, &'static str, &'static str), MediaGenError> {
    match provider.trim().to_ascii_lowercase().as_str() {
        "openai" => Ok(("openai", SECRET_OPENAI_API_KEY, "api.openai.com")),
        "google" => Ok((
            "google",
            SECRET_GEMINI_API_KEY,
            "generativelanguage.googleapis.com",
        )),
        "xai" => Ok(("xai", SECRET_XAI_API_KEY, "api.x.ai")),
        other => Err(MediaGenError::InvalidRequest(format!(
            "Provider '{other}' does not accept a direct API key."
        ))),
    }
}
