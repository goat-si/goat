//! What the host's artifact commands need besides the store: refusals as command errors, the links of
//! this machine's artifacts, and the model behind `window.goat.ai`.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use goat2_contracts::{
    ArtifactCapabilities, ArtifactId, ArtifactSnapshotErrorCode as Code, CommandError,
    ModelSelection, ThreadId,
};
use goat2_host_assets::artifact_ai::gate::ArtifactAiGate;
use goat2_host_assets::artifact_ai::{
    ArtifactAiProvider, CompletionChannel, IsolatedCompletionRequest, IsolatedTextCompletion,
    MAX_TIMEOUT,
};
use goat2_host_assets::artifact_render::ArtifactRenderService;
use goat2_host_assets::artifact_snapshot::SnapshotError;
use goat2_host_engines::providers::Providers;
use goat2_host_gateway::gateway::artifact_shares::{ArtifactShares, ShareAddress, ShareRefusal};
use goat2_host_kit::settings::SettingsStore;
use goat2_host_secrets::approval_values::ApprovalValues;
use goat2_host_secrets::store::SecretStore;
use goat2_host_store::artifacts::{ArtifactStore, ArtifactStoreConfig};
use serde_json::Value;

use crate::api::{ErrorCode, SurfaceResult};
use crate::core::git_text_context::text_generation_route;
use crate::core::instructions::extract_reasoning_effort;

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

/// Opens the store when the switch is on. A store that cannot open (another process owns it, a
/// newer schema, an I/O error) leaves the host running without it.
pub fn open_store(
    enabled: bool,
    data_dir: &Path,
    host_id: &str,
    limit_gib: u32,
) -> Option<ArtifactStore> {
    if !enabled {
        return None;
    }
    match ArtifactStore::open(ArtifactStoreConfig::new(data_dir, host_id)) {
        Ok((store, report)) => {
            if report != Default::default() {
                tracing::info!(?report, "artifact store recovered at open");
            }
            store.set_byte_limit(goat2_contracts::artifact_limit_bytes(limit_gib));
            Some(store)
        }
        Err(error) => {
            tracing::warn!(
                code = error.code.as_str(),
                detail = error.detail,
                "artifact store is not available"
            );
            None
        }
    }
}

/// The links of this machine's artifacts, with their keys in the gateway's `secrets`; none when the
/// keys or the folder are not available.
pub fn open_shares(
    data_dir: &Path,
    secrets: &dyn SecretStore,
    artifacts: &ArtifactStore,
    approved: &Arc<ApprovalValues>,
) -> Option<Arc<ArtifactShares>> {
    let opened = ArtifactShares::open(
        &data_dir.join("artifact-shares"),
        secrets,
        artifacts.clone(),
        approved.clone(),
        ShareAddress::from_env(),
        Arc::new(now_ms),
    );
    opened
        .map(Arc::new)
        .inspect_err(|e| tracing::warn!(code = e.code, "artifact links are not available"))
        .ok()
}

/// Ends the links and the AI consent of an artifact that was deleted.
pub fn forget(
    shares: Option<&Arc<ArtifactShares>>,
    render: &Option<Arc<ArtifactRenderService>>,
    artifact: &ArtifactId,
) {
    if let Some(shares) = shares {
        shares.end_for(artifact);
    }
    if let Some(render) = render {
        render.forget_ai(artifact);
    }
}

/// A refused share action as a command error.
pub fn share_error(refused: ShareRefusal) -> CommandError {
    let code = match refused.code.as_str() {
        "not_found" => ErrorCode::NotFound,
        "invalid_request" => ErrorCode::InvalidRequest,
        "redaction_review_required" => ErrorCode::Conflict,
        "capability_not_publishable" => ErrorCode::FailedPrecondition,
        "share_limit" => ErrorCode::ResourceExhausted,
        "share_address_in_use" | "busy" | "revocation_unavailable" => ErrorCode::Unavailable,
        _ => ErrorCode::Internal,
    };
    CommandError {
        code,
        reason: refused.code,
        message: refused.detail.into(),
        retryable: false,
        details: None,
    }
}

/// Whether what a chat, or an artifact without its chat, holds may go to a model
/// (the Google Workspace AI-transfer policy).
pub type MaySend = Box<dyn Fn(&ThreadId, &ModelSelection) -> bool + Send + Sync>;

/// Turns `window.goat.ai` on for the artifacts this host renders.
pub fn install_ai(
    render: &ArtifactRenderService,
    data_dir: &Path,
    providers: &Arc<Providers>,
    settings: &Arc<SettingsStore>,
    may_send: MaySend,
) {
    let folder = data_dir.join("artifact-ai");
    let gate = ArtifactAiGate::open(&folder.join("ai.json"), Arc::new(now_ms));
    let model = BackgroundModel {
        providers: providers.clone(),
        settings: settings.clone(),
        workdir: folder.join("workdir"),
        may_send,
    };
    render.set_ai(Arc::new(gate), Arc::new(model));
}

/// The machine's background text model, asked only through its proven tool-free launch.
struct BackgroundModel {
    providers: Arc<Providers>,
    settings: Arc<SettingsStore>,
    /// Holds nothing; the driver runs in it.
    workdir: PathBuf,
    may_send: MaySend,
}

impl BackgroundModel {
    fn refuse(code: Code, detail: &'static str) -> SnapshotError {
        SnapshotError { code, detail }
    }

    fn none() -> SnapshotError {
        Self::refuse(
            Code::ProviderFailed,
            "no background text model is available",
        )
    }

    /// The background model, when it may receive what `holder` holds.
    fn selected(&self, holder: &ThreadId) -> Result<ModelSelection, SnapshotError> {
        let selection =
            text_generation_route(&self.providers, &self.settings).ok_or_else(Self::none)?;
        if !(self.may_send)(holder, &selection) {
            return Err(Self::refuse(
                Code::GoogleAiTransferBlocked,
                "this artifact may hold Google Workspace data the model may not receive",
            ));
        }
        Ok(selection)
    }
}

#[async_trait::async_trait]
impl ArtifactAiProvider for BackgroundModel {
    fn model(&self, holder: &ThreadId) -> Result<String, SnapshotError> {
        let selection = self.selected(holder)?;
        let (factory, target, _) = self
            .providers
            .factory_for_start(selection.instance_id.as_str())
            .map_err(|_| Self::none())?;
        let declared = ArtifactCapabilities {
            ai: true,
            ..Default::default()
        };
        let channel = CompletionChannel::Live {
            factory: factory.as_ref(),
            target: &target,
        };
        IsolatedTextCompletion::admit(&declared, &channel)?;
        Ok(selection.model)
    }

    async fn complete(
        &self,
        holder: &ThreadId,
        capabilities: ArtifactCapabilities,
        prompt: String,
        schema: Option<Value>,
    ) -> Result<Value, SnapshotError> {
        let selection = self.selected(holder)?;
        let (factory, target, _) = self
            .providers
            .factory_for_start(selection.instance_id.as_str())
            .map_err(|_| Self::none())?;
        std::fs::create_dir_all(&self.workdir)
            .map_err(|_| Self::refuse(Code::IoError, "the model's empty folder is missing"))?;
        let request = IsolatedCompletionRequest {
            reasoning_effort: extract_reasoning_effort(selection.options.as_deref()),
            model: selection.model,
            prompt,
            schema,
            cwd: self.workdir.clone(),
            timeout: MAX_TIMEOUT,
        };
        let channel = CompletionChannel::Live {
            factory: factory.as_ref(),
            target: &target,
        };
        tokio::time::timeout(
            MAX_TIMEOUT,
            IsolatedTextCompletion::complete(&capabilities, channel, request),
        )
        .await
        .unwrap_or_else(|_| {
            Err(Self::refuse(
                Code::ProviderFailed,
                "the model took too long",
            ))
        })
    }
}

/// A render refusal as a command error (value-free).
pub fn render_error(
    error: goat2_host_assets::artifact_render::RenderError,
) -> goat2_contracts::CommandError {
    use goat2_host_assets::artifact_render::RenderError;
    let (code, reason, message) = match error {
        RenderError::InvalidShell => (
            crate::api::ErrorCode::InvalidRequest,
            "invalid_shell",
            "This window's origin may not show artifacts",
        ),
        RenderError::NotRenderable => (
            crate::api::ErrorCode::FailedPrecondition,
            "not_renderable",
            "Only HTML artifacts open in a frame",
        ),
        RenderError::NotFound => (
            crate::api::ErrorCode::NotFound,
            "artifact_not_found",
            "This artifact or version is no longer available",
        ),
        RenderError::Store(_) => (
            crate::api::ErrorCode::Internal,
            "internal",
            "The artifact could not be opened",
        ),
    };
    goat2_contracts::CommandError {
        code,
        reason: reason.into(),
        message: message.into(),
        retryable: false,
        details: None,
    }
}

/// An `artifact_save_to_workspace` write refusal: a stable reason per cause, never the path.
pub fn save_refusal(error: std::io::Error) -> SurfaceResult {
    use std::io::ErrorKind as K;
    match error.kind() {
        K::AlreadyExists => SurfaceResult::err(
            ErrorCode::Conflict,
            "file_exists",
            "The file already exists.",
            false,
        ),
        K::InvalidInput => SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_path",
            "Choose a path inside the workspace, not through a link or into .git.",
            false,
        ),
        K::NotFound => SurfaceResult::err(
            ErrorCode::NotFound,
            "no_workspace",
            "This thread has no workspace folder to save into.",
            false,
        ),
        K::Unsupported => SurfaceResult::err(
            ErrorCode::Unavailable,
            "unsupported_platform",
            "Saving an artifact into a workspace is not available on this machine yet.",
            false,
        ),
        _ => SurfaceResult::err(
            ErrorCode::Unavailable,
            "write_failed",
            "The file could not be written.",
            false,
        ),
    }
}
