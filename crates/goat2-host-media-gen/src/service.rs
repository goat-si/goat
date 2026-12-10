//! Top-level `MediaGenService`: orchestrates BYOK validation, secret resolution,
//! input admission, vendor calls, blob persistence, and optional workspace save-path writes.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use goat2_contracts::{
    MEDIA_GENERATED_IMAGE_MAX_BYTES, MEDIA_GENERATED_VIDEO_MAX_BYTES, MediaCapabilitiesResponse,
    MediaEditImageArgs, MediaGenerateImageArgs, MediaGenerateVideoArgs, MediaGenerationResult,
    MediaKind, MediaOperation, MediaSaveOutputResult, RuntimeMode, SecretPlaintext, ThreadId,
};
use goat2_host_assets::assets::AssetService;
use goat2_host_secrets::{ManagedSecretsVault, system_clock};
use serde_json::json;
use tokio::sync::Semaphore;

use crate::capabilities::{
    SECRET_GEMINI_API_KEY, SECRET_OPENAI_API_KEY, SECRET_VERTEX_ACCESS_TOKEN,
    SECRET_VERTEX_LOCATION, SECRET_VERTEX_PROJECT, SECRET_XAI_API_KEY, build_capabilities,
};
use crate::error::MediaGenError;
use crate::idempotency::{Begin, IdempotencyCache};
use crate::imaging;
use crate::inputs::{InputRoots, read_image_input, read_video_input};
use crate::providers::{ProviderEndpoints, google, openai, xai};
use crate::save_path::{SavePathPolicy, validate_output_path, write_output_atomic};
use crate::validate::{
    ValidatedImageRequest, validate_edit_image, validate_generate_image, validate_generate_video,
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
        })
        .clone()
}

/// Caller context provided by `McpHost` or `WsHost` for each media operation.
#[derive(Debug, Clone)]
pub struct MediaExecutionContext {
    pub thread_id: Option<ThreadId>,
    pub workspace_root: Option<PathBuf>,
    pub runtime_mode: RuntimeMode,
    pub is_plan_mode: bool,
    pub is_phone_caller: bool,
}

/// Layer 2 host service for official BYOK media generation, editing, and output saving.
pub struct MediaGenService {
    assets: Arc<AssetService>,
    data_dir: PathBuf,
    endpoints: ProviderEndpoints,
    allow_env_fallback: bool,
    image_slots: Arc<Semaphore>,
    video_slots: Arc<Semaphore>,
    idempotency: Arc<IdempotencyCache>,
}

impl MediaGenService {
    pub fn new(assets: Arc<AssetService>, data_dir: PathBuf) -> Self {
        let rt = shared_runtime_for(&data_dir);
        Self {
            assets,
            data_dir,
            endpoints: ProviderEndpoints::default(),
            allow_env_fallback: true,
            image_slots: rt.image_slots,
            video_slots: rt.video_slots,
            idempotency: rt.idempotency,
        }
    }

    /// Construct with custom endpoints (used by offline mock HTTP tests).
    pub fn with_endpoints(
        assets: Arc<AssetService>,
        data_dir: PathBuf,
        endpoints: ProviderEndpoints,
        allow_env_fallback: bool,
    ) -> Self {
        let rt = shared_runtime_for(&data_dir);
        Self {
            assets,
            data_dir,
            endpoints,
            allow_env_fallback,
            image_slots: rt.image_slots,
            video_slots: rt.video_slots,
            idempotency: rt.idempotency,
        }
    }

    /// Return the full capability catalog annotated with live secret readiness.
    pub fn capabilities(&self) -> MediaCapabilitiesResponse {
        build_capabilities(|name| self.has_allowlisted_secret(name))
    }

    /// Generate an image via official BYOK APIs and persist it into thread blobs (+ optional `output_path`).
    pub async fn generate_image(
        &self,
        ctx: &MediaExecutionContext,
        args: &MediaGenerateImageArgs,
    ) -> Result<MediaGenerationResult, MediaGenError> {
        if let Some(thread_id) = &ctx.thread_id {
            validate_thread_id(thread_id)?;
        }
        if ctx.thread_id.is_none() && args.output_path.is_some() {
            return Err(MediaGenError::PathDenied(
                "Studio cannot save to an arbitrary path.".into(),
            ));
        }
        let policy = self.save_policy(ctx);
        let validated =
            validate_generate_image(args, &policy, |name| self.has_allowlisted_secret(name))?;
        self.execute_image(
            ctx,
            validated,
            MediaOperation::GenerateImage,
            args.client_request_id.as_deref(),
            &json!(args),
        )
        .await
    }

    /// Edit an image via official BYOK APIs and persist it into thread blobs (+ optional `output_path`).
    pub async fn edit_image(
        &self,
        ctx: &MediaExecutionContext,
        args: &MediaEditImageArgs,
    ) -> Result<MediaGenerationResult, MediaGenError> {
        if let Some(thread_id) = &ctx.thread_id {
            validate_thread_id(thread_id)?;
        }
        if ctx.thread_id.is_none() && args.output_path.is_some() {
            return Err(MediaGenError::PathDenied(
                "Studio cannot save to an arbitrary path.".into(),
            ));
        }
        let policy = self.save_policy(ctx);
        let validated =
            validate_edit_image(args, &policy, |name| self.has_allowlisted_secret(name))?;
        self.execute_image(
            ctx,
            validated,
            MediaOperation::EditImage,
            args.client_request_id.as_deref(),
            &json!(args),
        )
        .await
    }

    /// Generate or edit a video via official BYOK APIs and persist it into thread blobs (+ optional `output_path`).
    pub async fn generate_video(
        &self,
        ctx: &MediaExecutionContext,
        args: &MediaGenerateVideoArgs,
    ) -> Result<MediaGenerationResult, MediaGenError> {
        if let Some(thread_id) = &ctx.thread_id {
            validate_thread_id(thread_id)?;
        }
        if ctx.thread_id.is_none() && args.output_path.is_some() {
            return Err(MediaGenError::PathDenied(
                "Studio cannot save to an arbitrary path.".into(),
            ));
        }
        let policy = self.save_policy(ctx);
        let validated =
            validate_generate_video(args, &policy, |name| self.has_allowlisted_secret(name))?;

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
            match validated.profile.provider {
                "xai" => {
                    let key = self.require_secret(SECRET_XAI_API_KEY)?;
                    xai::run_video(
                        &validated,
                        first_frame.as_ref(),
                        last_frame.as_ref(),
                        &keyframes,
                        &references,
                        source_video.as_ref(),
                        &key,
                        &self.endpoints,
                    )
                    .await?
                }
                "google" if validated.profile.model_id.starts_with("veo-") => {
                    let token = self.require_secret(SECRET_VERTEX_ACCESS_TOKEN)?;
                    let project = self.require_secret(SECRET_VERTEX_PROJECT)?;
                    let location = self
                        .read_allowlisted_secret(SECRET_VERTEX_LOCATION)
                        .map(|s| s.as_str().to_owned())
                        .unwrap_or_else(|| "us-central1".to_owned());
                    google::run_video_vertex_veo(
                        &validated,
                        first_frame.as_ref(),
                        last_frame.as_ref(),
                        &token,
                        project.as_str(),
                        &location,
                        &self.endpoints,
                    )
                    .await?
                }
                "google" => {
                    let key = self.require_secret(SECRET_GEMINI_API_KEY)?;
                    google::run_video_omni(
                        &validated,
                        first_frame.as_ref(),
                        last_frame.as_ref(),
                        &references,
                        source_video.as_ref(),
                        &key,
                        &self.endpoints,
                    )
                    .await?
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
            match validated.profile.provider {
                "openai" => {
                    let key = self.require_secret(SECRET_OPENAI_API_KEY)?;
                    openai::run_image(
                        &validated,
                        &references,
                        mask.as_ref(),
                        &key,
                        &self.endpoints,
                    )
                    .await?
                }
                "google" => {
                    let key = self.require_secret(SECRET_GEMINI_API_KEY)?;
                    google::run_image(
                        &validated,
                        &references,
                        mask.as_ref(),
                        &key,
                        &self.endpoints,
                    )
                    .await?
                }
                "xai" => {
                    let key = self.require_secret(SECRET_XAI_API_KEY)?;
                    xai::run_image(&validated, &references, &key, &self.endpoints).await?
                }
                other => {
                    return Err(MediaGenError::UnsupportedCapability(format!(
                        "Unsupported image provider '{other}'."
                    )));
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
            validated.profile.provider,
            validated.profile.model_id,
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

    fn has_allowlisted_secret(&self, name: &str) -> bool {
        if !Self::is_allowlisted_secret(name) {
            return false;
        }
        if let Ok(vault) = ManagedSecretsVault::open(self.data_dir.join("secrets"), system_clock())
            && vault.has_secret_by_name(name).unwrap_or(false)
        {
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
                "Missing required API key '{name}'. Add it in Settings > Secrets."
            ))
        })
    }
}
