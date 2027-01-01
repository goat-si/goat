//! Shared port types, request argument structs, error enums, and small helper traits for
//! [`super::WsHost`] and [`super::McpHost`].

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use goat2_contracts::{
    ArtifactRecord, CommandError, CommandValue, GoogleAiTransferPolicyState,
    GoogleWorkspaceMarkReview, MachineRef, OrchestrationRequest, RuntimeMode, UsageLedgerSnapshot,
    WidgetDisplayMode,
};
use serde::{Deserialize, Serialize};

use super::{ErrorCode, Reason, SurfaceResult, command_error};

/// One open view of a thread on another machine ([super::WsHost::open_remote_thread_view]).
pub trait RemoteThreadView: Send + Sync {
    /// The viewed thread started a child on `machine` (a `thread_created` item's `targetMachine`);
    /// `at` is the line's RFC 3339 time (an unreadable one counts as the oldest launch).
    fn launched_on(&self, machine: &MachineRef, at: &str);
}

/// The storage cleanup run feed (the latest run and the runs that ended last), now and on every
/// change ([super::WsHost::watch_storage_cleanup_run]).
pub type StorageCleanupRunWatch =
    tokio::sync::watch::Receiver<goat2_host_worktree::storage::RunFeed>;

/// The usage ledger feed of a host, now and on every change ([super::WsHost::watch_usage]).
pub type UsageWatch = tokio::sync::watch::Receiver<UsageLedgerSnapshot>;

/// One committed artifact change for `subscribe_artifacts` (GOAT Artifacts P1-B): the record after a
/// create, update or promote, or as it was when it was deleted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtifactUpdate {
    pub artifact: ArtifactRecord,
    pub deleted: bool,
}

/// The `notification_dismissed` feed of a host (N-2).
pub type DismissReceiver =
    tokio::sync::broadcast::Receiver<goat2_host_kit::notification_dismiss::NotificationDismissal>;

/// Thread workspace and runtime mode context resolved by the host for media generation.
#[derive(Debug, Clone)]
pub struct MediaCallerContext {
    pub workspace_root: Option<PathBuf>,
    pub runtime_mode: RuntimeMode,
    pub is_plan_mode: bool,
}

/// Query parameters for the loopback channel OAuth callback (`GET /api/channels/oauth/callback`).
/// `Debug` redacts `state`, `state_ref` and `handoff`.
#[derive(Clone, PartialEq, Eq)]
pub struct ChannelOAuthCallbackQuery {
    pub state: Option<String>,
    /// The channels bridge's transaction reference (its signed outer state's `jti`), which the bridge sends in
    /// place of the host's own `state` so the raw host state never appears in a browser-visible URL.
    pub state_ref: Option<String>,
    pub handoff: Option<String>,
    pub platform: Option<String>,
    pub error: Option<String>,
}

impl std::fmt::Debug for ChannelOAuthCallbackQuery {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ChannelOAuthCallbackQuery")
            .field("state", &self.state.as_ref().map(|_| "<redacted>"))
            .field("state_ref", &self.state_ref.as_ref().map(|_| "<redacted>"))
            .field("handoff", &self.handoff.as_ref().map(|_| "<redacted>"))
            .field("platform", &self.platform)
            .field("error", &self.error)
            .finish()
    }
}

/// Failure codes returned by [`ChannelOAuthCallbackApi::complete_loopback_callback`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChannelOAuthCallbackError {
    Disabled,
    /// The provider reported an error for a transaction this host started (checked before the error is believed).
    Denied,
    InvalidRequest(String),
    InvalidState,
    Upstream(String),
}

/// Port between `goat2-host-ws`'s `/api/channels/oauth/callback` route and the host's channel
/// OAuth runtime.
#[async_trait]
pub trait ChannelOAuthCallbackApi: Send + Sync + 'static {
    /// Server-enforced default-off gate (`Host::bot_channels_enabled()`).
    fn bot_channels_enabled(&self) -> bool;

    /// Redeems a loopback channel OAuth callback and returns a safe display label (e.g.
    /// `"Slack (Acme)"`) for the zero-JS HTML completion page.
    async fn complete_loopback_callback(
        &self,
        query: ChannelOAuthCallbackQuery,
    ) -> Result<String, ChannelOAuthCallbackError>;
}

/// Why the host did not take an answer about the Google Workspace AI-transfer policy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransferCommandError {
    InvalidConnector,
    UnknownProvider,
    /// The account, plan or key changed since the person saw it.
    FingerprintStale,
    /// The host cannot tell which exact Gemini key is in use.
    KeyNotAttestable,
    /// The sign-in is blocked, with the policy's reason.
    Blocked(Option<String>),
    Unavailable,
}

/// Why a chat's Google Workspace mark was not looked at, or not cleared.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkspaceMarkError {
    UnknownThread,
    /// The chat really holds some of it, or the person has not confirmed what GOAT cannot check.
    Kept(GoogleWorkspaceMarkReview),
    Unavailable,
}

/// The Google Workspace AI-transfer policy of this host's receivers.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TransferStates {
    pub default: Option<GoogleAiTransferPolicyState>,
    pub per_bot: BTreeMap<String, GoogleAiTransferPolicyState>,
    pub per_provider: BTreeMap<String, GoogleAiTransferPolicyState>,
}

/// Who sent a sealed secret frame, as the connection authenticated it.
#[derive(Debug, Clone)]
pub enum SealedSender {
    /// The window of this computer. Like the next three it has no device key.
    LocalWindow,
    /// A temporary web session, over an encrypted Pen session.
    WebSession,
    /// A browser that this host cannot place.
    Browser,
    /// A browser that is only signed in to the account, over an encrypted Pen session. It is not a paired phone.
    AccountBrowser,
    Phone {
        id: String,
        noise_pub: String,
    },
}

impl SealedSender {
    /// Where the person looks at the request, for the report of how an answer travels.
    pub fn viewer(&self) -> goat2_host_mesh::secret_route::Viewer {
        use goat2_host_mesh::secret_route::Viewer;
        match self {
            Self::LocalWindow => Viewer::LocalWindow,
            Self::Browser => Viewer::Unknown,
            Self::WebSession | Self::AccountBrowser | Self::Phone { .. } => Viewer::OtherDevice,
        }
    }

    /// Whether this is certainly a device of the person whose Vault this is: the window of this computer or a paired
    /// phone. Only those see which saved items fit a request, and only those may pick one.
    pub fn may_pick_saved_item(&self) -> bool {
        match self {
            Self::LocalWindow | Self::Phone { .. } => true,
            Self::WebSession | Self::Browser | Self::AccountBrowser => false,
        }
    }
}

/// `html.render` / `html_render` (Part 12 Visualize, Clean-Slate):
/// exactly one of `html` (fragment <= 256 KiB) and `path` (full-access threads only).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HtmlRenderArgs {
    /// An absolute .html file, at most 4096 UTF-16 units; only a full-access thread may pass one.
    #[serde(default)]
    pub path: Option<String>,
    /// Inline HTML fragment, 1 to 262144 UTF-8 bytes (256 KiB).
    #[serde(default)]
    pub html: Option<String>,
    /// 1 to 200 UTF-16 units; trimmed when kept ("HTML" when only spaces).
    pub title: String,
    /// Optional initial height hint in CSS pixels (clamped to 80-2000 when kept); omit to auto-measure.
    #[serde(default)]
    pub height: Option<f64>,
    /// Optional display width mode (`inline` | `wide`). Defaults to `inline`.
    #[serde(default)]
    pub mode: Option<WidgetDisplayMode>,
    #[serde(default)]
    pub client_request_id: Option<String>,
}

impl HtmlRenderArgs {
    /// Validate lengths, UTF-8 fragment cap (256 KiB), and optional finite height.
    pub fn check(&self) -> Result<(), String> {
        let units = |s: &str| s.encode_utf16().count();
        if let Some(html) = &self.html
            && (html.is_empty() || html.len() > goat2_contracts::limits::WIDGET_STREAM_MAX_BYTES)
        {
            return Err("html must be 1 to 262144 bytes (256 KiB)".into());
        }
        if let Some(path) = &self.path
            && units(path) > crate::html_render::MAX_PATH_LENGTH
        {
            return Err("path must be at most 4096 characters".into());
        }
        if !(1..=crate::html_render::MAX_TITLE_LENGTH).contains(&units(&self.title)) {
            return Err("title must be 1 to 200 characters".into());
        }
        if let Some(height) = self.height
            && (!height.is_finite() || height.abs() > 9_007_199_254_740_991.0)
        {
            return Err("height must be a finite number".into());
        }
        Ok(())
    }
}

/// `host.diagnostics` (`goat_host_diagnostics`) arguments.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HostDiagnosticsArgs {
    #[serde(default)]
    pub include_logs: Option<bool>,
    #[serde(default)]
    pub log_limit: Option<usize>,
    #[serde(default)]
    pub min_log_level: Option<crate::diagnostics::HostLogLevel>,
    #[serde(default)]
    pub log_category: Option<String>,
    #[serde(default)]
    pub rescan_strays: Option<bool>,
    #[serde(default)]
    pub rescan_storage: Option<bool>,
    #[serde(default)]
    pub host: Option<String>,
}

/// Items one `storage.clean` call may name (v1 `STORAGE_CLEAN_MAX_ITEMS`, storageUsage.ts @916b5ccc1b2).
pub const STORAGE_CLEAN_MAX_ITEMS: usize = 200;

/// `storage.usage` (`goat_storage_usage`) arguments.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StorageUsageArgs {
    /// Scan now instead of answering from the last scan.
    #[serde(default)]
    pub rescan: Option<bool>,
}

/// One item a `storage.clean` call names, exactly as `storage.usage` or a dry run listed it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StorageCleanItemArg {
    pub id: String,
    pub token: String,
}

/// `storage.clean` (`goat_storage_clean`) arguments. A dry run (the default) deletes nothing.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StorageCleanArgs {
    #[serde(default)]
    pub items: Option<Vec<StorageCleanItemArg>>,
    #[serde(default)]
    pub dry_run: Option<bool>,
    #[serde(default)]
    pub client_request_id: Option<String>,
}

impl StorageCleanArgs {
    /// True unless the caller asked to delete (`dryRun: false`).
    pub fn is_dry_run(&self) -> bool {
        self.dry_run != Some(false)
    }

    /// v1's schema checks (storageUsage.ts @916b5ccc1b2) and the required key, before any key is
    /// reserved or a person is asked.
    pub fn check(&self) -> Result<(), String> {
        let text = |s: &str| !s.trim().is_empty() && s.encode_utf16().count() <= 256;
        if let Some(items) = &self.items {
            if !(1..=STORAGE_CLEAN_MAX_ITEMS).contains(&items.len()) {
                return Err(format!(
                    "items must list 1 to {STORAGE_CLEAN_MAX_ITEMS} entries"
                ));
            }
            if items.iter().any(|i| !text(&i.id) || !text(&i.token)) {
                return Err("each item needs the id and token storage.usage listed".into());
            }
        }
        if !self.client_request_id.as_deref().is_some_and(text) {
            return Err("clientRequestId is required".into());
        }
        if !self.is_dry_run() && self.items.is_none() {
            return Err(
                "dryRun:false needs items, each {id, token} as storage.usage or a dry run listed them"
                    .into(),
            );
        }
        Ok(())
    }
}

/// What the person's thread group frames (`subscribe_thread_groups`, `orchestration_change`, P15-6) need from
/// the host. goat2-host-mcp-dispatch's `McpSurface` implements it; goat2-host hands it to the WebSocket router
/// (goat2-host-ws `WsOptions::orchestration`).
#[async_trait]
pub trait OrchestrationUi: Send + Sync + 'static {
    /// This host's thread groups, the store `thread_group.*` and the frames share; `Err` says why there is none.
    fn thread_group_store(
        &self,
    ) -> Result<Arc<goat2_host_store::thread_groups::ThreadGroupStore>, String>;
    /// The person's `orchestration_change` (a thread group change or a force stop), replayed by
    /// `client_request_id`: answered with `threadGroup`, `threadGroupDeleted` or `forceStop`.
    async fn person_orchestration(
        &self,
        client_request_id: &str,
        request: OrchestrationRequest,
    ) -> Result<CommandValue, CommandError>;
    /// This host's external jobs, the store the `job.*` tools, `thread.launch` and the frames share.
    fn external_job_store(
        &self,
    ) -> Result<Arc<crate::external_jobs::ExternalJobStore>, crate::external_jobs::JobError> {
        Err(crate::external_jobs::JobError::unavailable(
            "this host keeps no external jobs",
        ))
    }
}

/// What the person's thread group frames answer on a router without [OrchestrationUi].
pub fn thread_groups_not_served() -> CommandError {
    command_error(Reason::NotAvailable, "this host keeps no thread groups")
}

/// Shared default-method error constructor for `WsHost` / `McpHost` `Reason::NotAvailable` replies.
pub(super) fn not_available(message: &str) -> CommandError {
    command_error(Reason::NotAvailable, message)
}

/// Shared boxed default-method error constructor for `WsHost` `Reason::NotAvailable` replies.
pub(super) fn not_available_boxed(message: &str) -> Box<CommandError> {
    Box::new(not_available(message))
}

/// Shared default-method error constructor for `McpHost` `ErrorCode::Unavailable` replies.
pub(super) fn unavailable(reason: &str, message: impl Into<String>) -> SurfaceResult {
    SurfaceResult::err(ErrorCode::Unavailable, reason, message, false)
}

/// Shared default-method error constructor for `McpHost` `"not_supported"` replies with custom text.
pub(super) fn not_supported_msg(message: impl Into<String>) -> SurfaceResult {
    unavailable("not_supported", message)
}

/// Shared default-method error constructor for `McpHost` `"<op> is not supported here"` replies.
pub(super) fn not_supported(op: &str) -> SurfaceResult {
    not_supported_msg(format!("{op} is not supported here"))
}

/// Shared default-method error constructor for `McpHost` `"memory_unavailable"` replies.
pub(super) fn memory_unavailable(op: &str) -> SurfaceResult {
    unavailable("memory_unavailable", format!("{op} is not supported here"))
}
