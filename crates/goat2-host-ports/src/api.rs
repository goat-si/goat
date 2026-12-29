//! The host's internal API: what the MCP and WebSocket modules call, implemented by the core.
//!
//! Keeping this seam narrow lets `mcp/` and `ws/` be built and tested against a test double,
//! and lets the core change without touching the transports.
//!
//! The data types (arguments, envelope, commands, live updates) live in goat2-host-api (PART_HOT
//! Wave 0b) and are re-exported here, so `crate::api::...` and `goat2_host::api::...` keep
//! resolving. WsHost and McpHost moved here from goat2-host (PART_HOT Wave 2 W2-ports).

pub use goat2_host_api::*;

use std::sync::Arc;

use async_trait::async_trait;
use goat2_contracts::{ThreadCard, ThreadId};
use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;

use crate::store::ThreadStore;

/// One open view of a thread on another machine ([WsHost::open_remote_thread_view]).
pub trait RemoteThreadView: Send + Sync {
    /// The viewed thread started a child on `machine` (a `thread_created` item's `targetMachine`);
    /// `at` is the line's RFC 3339 time (an unreadable one counts as the oldest launch).
    fn launched_on(&self, machine: &goat2_contracts::MachineRef, at: &str);
}

/// The storage cleanup run feed (the latest run and the runs that ended last), now and on every
/// change ([WsHost::watch_storage_cleanup_run]).
pub type StorageCleanupRunWatch =
    tokio::sync::watch::Receiver<goat2_host_worktree::storage::RunFeed>;

/// The usage ledger feed of a host, now and on every change ([WsHost::watch_usage]).
pub type UsageWatch = tokio::sync::watch::Receiver<goat2_contracts::UsageLedgerSnapshot>;

/// One committed artifact change for `subscribe_artifacts` (GOAT Artifacts P1-B): the record after a
/// create, update or promote, or as it was when it was deleted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtifactUpdate {
    pub artifact: goat2_contracts::ArtifactRecord,
    pub deleted: bool,
}

/// The `notification_dismissed` feed of a host (N-2).
pub type DismissReceiver =
    tokio::sync::broadcast::Receiver<goat2_host_kit::notification_dismiss::NotificationDismissal>;

/// Thread workspace and runtime mode context resolved by the host for media generation.
#[derive(Debug, Clone)]
pub struct MediaCallerContext {
    pub workspace_root: Option<std::path::PathBuf>,
    pub runtime_mode: goat2_contracts::RuntimeMode,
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
    Kept(goat2_contracts::GoogleWorkspaceMarkReview),
    Unavailable,
}

/// The Google Workspace AI-transfer policy of this host's receivers.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TransferStates {
    pub default: Option<goat2_contracts::GoogleAiTransferPolicyState>,
    pub per_bot: std::collections::BTreeMap<String, goat2_contracts::GoogleAiTransferPolicyState>,
    pub per_provider:
        std::collections::BTreeMap<String, goat2_contracts::GoogleAiTransferPolicyState>,
}

/// Who sent a sealed secret frame, as the connection authenticated it.
#[derive(Debug, Clone)]
pub enum SealedSender {
    /// The window of this computer. Like the next two it has no device key.
    LocalWindow,
    /// A temporary web session, over an encrypted Pen session.
    WebSession,
    /// A browser that this host cannot place.
    Browser,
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
            Self::WebSession | Self::Phone { .. } => Viewer::OtherDevice,
        }
    }

    /// Whether this is certainly a device of the person whose Vault this is: the window of this computer or a paired
    /// phone. Only those see which saved items fit a request, and only those may pick one.
    pub fn may_pick_saved_item(&self) -> bool {
        match self {
            Self::LocalWindow | Self::Phone { .. } => true,
            Self::WebSession | Self::Browser => false,
        }
    }
}

/// What the WebSocket module needs from the host.
#[async_trait]
pub trait WsHost: Send + Sync + 'static {
    /// Whether a thread here holds Google Workspace data that may not leave this machine.
    fn keeps_chat_text_here(&self, thread: &goat2_contracts::ThreadId) -> bool {
        let _ = thread;
        true
    }
    /// Only an eligible desktop with a running automatic control record can negotiate enrollment.
    fn fleet_hub_enabled(&self) -> bool {
        false
    }

    /// Current relay counters for peer host status.
    fn relay_telemetry(&self) -> Option<goat2_fleet::RelayTrafficCounters> {
        None
    }
    /// Live shared asset service for persisting generated media blobs and minting URLs.
    fn asset_service(&self) -> Option<Arc<goat2_host_assets::assets::AssetService>> {
        None
    }
    /// Workspace root and runtime mode for `thread_id`, used by media-gen save-path checks.
    async fn thread_media_context(
        &self,
        _thread_id: &goat2_contracts::ThreadId,
    ) -> Option<MediaCallerContext> {
        None
    }
    /// Host-owned root for local storage measurement.
    fn storage_measure_dir(&self) -> Option<std::path::PathBuf> {
        None
    }
    /// Removes the debug output build tools made in this host's idle worktrees, or says what would go.
    async fn clean_build_outputs(
        &self,
        _dry_run: bool,
    ) -> Result<goat2_contracts::BuildOutputCleanup, CommandError> {
        Err(command_error(
            Reason::NotAvailable,
            "this host has no worktrees",
        ))
    }
    /// B-08: the data directory whose `bot-api.json` holds this host's bot API keys; None = this
    /// host serves no `bot_api` frames.
    fn bot_api_data_dir(&self) -> Option<std::path::PathBuf> {
        None
    }
    /// Data directory under which owner-only remote invocation audit logs are written
    /// (`<data_dir>/audit/remote-calls.jsonl`); None disables audit writing on synthetic test hosts.
    fn audit_data_dir(&self) -> Option<std::path::PathBuf> {
        None
    }
    /// Whether this host serves `codex_hooks` (`list` and `update`) for Codex hook approval.
    fn codex_hooks_served(&self) -> bool {
        false
    }
    /// Serve a `codex_hooks` UI request (`list` or `update`). Returns `None` when not served.
    async fn codex_hooks(
        &self,
        _request: goat2_contracts::CodexHooksRequest,
    ) -> Option<Result<goat2_contracts::CodexHooksResult, CommandError>> {
        None
    }
    /// Restore and expire origin-owned remote card subscriptions for this Pen session.
    fn reconcile_remote_card_holds(&self, _links: &Arc<crate::pen_links::PenLinks>) {}
    /// The UI bearer token (`GOAT2_HOST_TOKEN` or generated).
    fn ui_token(&self) -> String;
    /// Read-only store access for replay and pages (call body reads in `spawn_blocking`).
    fn store(&self) -> Arc<dyn ThreadStore>;
    /// Current bot profiles.
    fn bots(&self) -> Vec<BotProfile>;
    /// Recheck the installed roster at delivery, including events queued before a Hub change.
    /// Hosts without an automatic roster keep their ordinary local feed.
    fn bot_event_visible(&self, _id: &goat2_contracts::BotId) -> bool {
        true
    }
    /// The bot's work rows (S5, `bot_work_changed`): sent with every cards answer too, so a
    /// subscription that lagged or reset gets the rows it may have missed. Empty by default.
    /// The main bot's last proactive status, from memory (never a database read): None while
    /// proactive never ran on this host.
    fn proactive_status(&self) -> Option<Arc<goat2_contracts::ProactiveStatusSnapshot>> {
        None
    }
    fn bot_work_rows(&self, _bot_id: &goat2_contracts::BotId) -> Vec<goat2_contracts::BotWorkRow> {
        Vec::new()
    }
    /// A card as clients see it: the stored card with host-derived state overlaid (`unread`, and
    /// `fenced` from the host's memory). Every card a cards subscription hands out goes through this.
    fn serve_card(&self, card: ThreadCard) -> ThreadCard {
        card
    }
    /// Serve an initial answer without reading historical logs. The flag requests a later refresh.
    fn serve_snapshot_card(&self, card: ThreadCard) -> (ThreadCard, bool) {
        (self.serve_card(card), false)
    }
    /// Resolve snapshot cards whose historical unread state was not cached.
    fn refresh_snapshot_cards(&self, _threads: Vec<ThreadId>) {}
    /// Threads whose card carries host-only state now (fenced threads): a resumed cards
    /// subscription sends them even when their cardSeq is at or below its cursor.
    fn overlaid_threads(&self) -> Vec<ThreadId> {
        Vec::new()
    }
    /// Threads whose read state (`unread`) was served again at or after `card_seq` without a new
    /// cardSeq (mark_read): a cards subscription resuming from that cursor may have missed it, so
    /// it sends their cards again, same cardSeq.
    fn read_refreshed_since(&self, _card_seq: u64) -> Vec<ThreadId> {
        Vec::new()
    }
    /// Subscribe before reading so no change is missed; dedupe by `cardSeq`.
    fn watch_cards(&self) -> broadcast::Receiver<CardUpdate>;
    /// Subscribe to a thread's live changes plus a snapshot of items still streaming.
    /// Subscribe before reading the log; dedupe lines by `seq`.
    fn watch_thread(
        &self,
        thread_id: &ThreadId,
    ) -> (broadcast::Receiver<ThreadLive>, Vec<StreamingItem>);
    /// A person opened `thread_id` (a live thread subscription on this host); the view stays open
    /// until the returned value is dropped. The host keeps card links to the machines the thread
    /// launched children on while it is open. The default is a host without that bookkeeping.
    fn open_thread_view(&self, _thread_id: &ThreadId) -> Option<Box<dyn Send + Sync>> {
        None
    }
    /// A person opened a thread that runs on another machine through this host (a forwarded
    /// thread subscription); the view stays open until the returned value is dropped. The relay
    /// reports each machine the thread started a child on (its `thread_created` items), and this
    /// host keeps card links to them while the view is open, as [Self::open_thread_view] does for
    /// its own threads. The default is a host without that bookkeeping.
    fn open_remote_thread_view(&self) -> Option<Box<dyn RemoteThreadView>> {
        None
    }
    /// The machines `thread_id` (a thread of this host) launched children on that are among
    /// `devices` (the asking peer's bound machines), newest first, each as
    /// `{"machine": MachineRef, "at": RFC 3339}`: the answer to a peer that shows the thread and asks on
    /// its thread stream (`ui_thread_view.child_machines/1`). The default is a host that launched none.
    fn thread_child_machines(
        &self,
        _thread_id: &ThreadId,
        _devices: &[String],
    ) -> Vec<serde_json::Value> {
        Vec::new()
    }
    /// The device ids this host's mesh is bound to (at most 64, sorted): the machines it could link,
    /// named in a child_machines ask so the owner answers only with those. The default is none.
    fn mesh_bound_devices(&self) -> Vec<String> {
        Vec::new()
    }
    /// Which of `streams` (stream ids of the thread) are still live now. A stream leaves the
    /// live set before the line that ends it (its item.completed, or the run's run.finished) is
    /// appended, so text sent for a stream found live here always reaches the subscriber before
    /// that line; text of a stream not found live is never sent. A lookup under the host's live
    /// lock: callers send their frames after it returns, never while it is held.
    fn live_streams(&self, thread_id: &ThreadId, streams: &[u64])
    -> std::collections::HashSet<u64>;
    /// Running items captured after replay under the host's publication fence.
    fn running_items(&self, thread_id: &ThreadId) -> Vec<Arc<goat2_contracts::TurnItem>>;
    /// Whether a queued start still names the currently running item.
    fn item_is_running(&self, thread_id: &ThreadId, item: &Arc<goat2_contracts::TurnItem>) -> bool;
    /// Resolves once restart recovery ended (P4-B), with its error when it failed; a host without
    /// one at once. Reads of state recovery loads (the bots, the usage ledger) wait for it.
    async fn wait_operational(&self) -> Result<(), String> {
        Ok(())
    }
    /// Run one UI command (a [Command] frame for which [is_command] is true). Deduped by
    /// `clientRequestId`; the caller answers with the current frame's `reqId`.
    async fn command(&self, command: Command) -> CommandReply;
    /// Run one UI command attributed to a specific UI WebSocket connection (used by
    /// `open_machine` and `set_machine_interest` to fold and clean up per-connection interest).
    async fn command_from_connection(
        &self,
        conn_id: u64,
        conn_alive: Arc<std::sync::atomic::AtomicBool>,
        command: Command,
    ) -> CommandReply {
        let _ = (conn_id, conn_alive);
        self.command(command).await
    }
    /// open_secret_intake and answer_secret_envelope, with the sender that the connection authenticated. The other
    /// command entries refuse both frames, because they do not know it.
    async fn sealed_secret_command(&self, sender: SealedSender, command: Command) -> CommandReply {
        let _ = (sender, command);
        Err(command_error(
            Reason::NotAvailable,
            "sealed answers are not available on this machine",
        ))
    }
    /// Whether this host makes offers for sealed answers (HostFrame::HostStatus.secretIntake).
    fn takes_sealed_answers(&self) -> bool {
        false
    }
    /// Phone commands carry a trusted transport identity, never a client-supplied flag.
    /// Hosts that do not implement phone workspace authorization fail closed for rebinds.
    async fn command_from_phone_connection(
        &self,
        conn_id: u64,
        conn_alive: Arc<std::sync::atomic::AtomicBool>,
        command: Command,
    ) -> CommandReply {
        if matches!(command, Command::ChangeThreadWorkspace { .. }) {
            return Err(command_error(
                Reason::NotAvailable,
                "Phone workspace changes are unavailable.",
            ));
        }
        self.command_from_connection(conn_id, conn_alive, command)
            .await
    }
    /// Release per-connection UI state (machine interests and opened pins) when a UI socket closes.
    fn disconnect_ui(&self, conn_id: u64) {
        let _ = conn_id;
    }
    /// Acquire a bounded keep-awake activity lease for an active remote web/mobile client session.
    fn acquire_remote_keep_awake_lease(&self) -> Option<goat2_host_kit::keep_awake::ActivityLease> {
        None
    }
    /// Record a fire-and-forget client surface presence heartbeat for `conn_id`.
    /// When `is_phone` is true, the host forces `ClientSurfaceKind::Mobile`.
    fn update_presence(
        &self,
        conn_id: u64,
        is_phone: bool,
        update: goat2_host_kit::presence_registry::PresenceUpdate,
    ) {
        let _ = (conn_id, is_phone, update);
    }
    /// `notification_dismissed` frames (N-2) for connections that registered client presence;
    /// None = this host sends none.
    fn notification_dismissals(&self) -> Option<DismissReceiver> {
        None
    }
    /// The `providers` list: the current value (`None` until the first probes finished) and
    /// every change.
    fn watch_providers(&self) -> tokio::sync::watch::Receiver<crate::providers::ProviderList> {
        tokio::sync::watch::channel(None).1
    }
    /// Whether this host delivers G16 provider handoffs (`HostFrame::Providers.providerHandoff`).
    fn provider_handoff(&self) -> bool {
        false
    }
    /// The thread search index (`search_threads`, P5-S); None = this host serves no search.
    fn search_index(&self) -> Option<Arc<crate::search::SearchIndex>> {
        None
    }
    /// Optional peer search client for multi-machine fan-out in `search_threads`.
    fn peer_search_client(&self) -> Option<Arc<dyn crate::search::federated::PeerSearchClient>> {
        self.search_index()
            .and_then(|index| index.peer_search_client())
    }
    /// The `projects` list (live projects, stored order): the current value and every change, or why
    /// this host serves no projects.
    fn watch_projects(
        &self,
    ) -> Result<tokio::sync::watch::Receiver<Vec<goat2_contracts::Project>>, String>;
    fn watch_project_clones(
        &self,
    ) -> tokio::sync::watch::Receiver<Vec<goat2_contracts::ProjectCloneSnapshot>>;
    fn start_project_clone(
        &self,
        _req: crate::projects::StartProjectCloneRequest,
    ) -> Result<goat2_contracts::ProjectCloneStarted, Box<goat2_contracts::CommandError>> {
        Err(Box::new(goat2_contracts::CommandError {
            code: goat2_contracts::AgentSurfaceErrorCode::Unavailable,
            reason: "not_available".into(),
            message: "Project cloning is unavailable.".into(),
            retryable: false,
            details: None,
        }))
    }
    async fn cancel_project_clone(
        &self,
        _id: &str,
    ) -> Option<goat2_contracts::ProjectCloneActionResult> {
        None
    }
    /// Host settings, current value and every change.
    fn watch_settings(&self) -> tokio::sync::watch::Receiver<goat2_contracts::HostSettings>;
    /// What of this host's settings file was not read (#5720), sent on every `settings` frame; fixed until the host
    /// starts again. None = the file read whole.
    fn settings_read_issue(&self) -> Option<goat2_contracts::HostSettingsReadIssue> {
        None
    }
    /// This host's remote live access fence ([goat2_host_kit::live_access]): what people on other
    /// machines and paired phones may watch and control live. None means the fence is unavailable,
    /// so the host never advertises `live_access/1`.
    fn live_access(&self) -> Option<goat2_host_kit::live_access::LiveAccessFence> {
        None
    }
    /// Client appearance settings (`<dataDir>/settings/client.json`), current value and every
    /// change; None = this host serves no appearance feed.
    fn watch_appearance(
        &self,
    ) -> Option<tokio::sync::watch::Receiver<goat2_contracts::ClientAppearanceSettings>> {
        None
    }
    /// The store behind `watch_appearance`, for the theme routes; None = this host serves none.
    fn appearance_store(
        &self,
    ) -> Option<std::sync::Arc<goat2_host_assets::appearance::AppearanceStore>> {
        None
    }
    /// Save the person's Settings > Appearance change (`update_appearance`: theme mode, active
    /// palette, imported themes): the settings now saved, or why nothing was written. A saved change
    /// reaches every `watch_appearance` receiver. Hosts that serve `watch_appearance` serve this.
    fn update_appearance(
        &self,
        _patch: goat2_contracts::ClientAppearancePatch,
    ) -> Result<goat2_contracts::ClientAppearanceSettings, Box<CommandError>> {
        Err(Box::new(command_error(
            Reason::NotAvailable,
            "appearance settings are not kept by this host",
        )))
    }
    fn read_client_preferences(
        &self,
    ) -> Result<goat2_contracts::ClientPreferences, Box<CommandError>> {
        Err(Box::new(command_error(
            Reason::NotAvailable,
            "client settings unavailable",
        )))
    }
    fn update_client_preferences(
        &self,
        _patch: goat2_contracts::ClientPreferencesPatch,
    ) -> Result<goat2_contracts::ClientPreferences, Box<CommandError>> {
        Err(Box::new(command_error(
            Reason::NotAvailable,
            "client settings unavailable",
        )))
    }
    fn main_bot_model_chosen_by_person(&self) -> Option<bool> {
        None
    }
    /// This machine's custom keyboard shortcuts (`<dataDir>/keybindings.json`), current rules and every
    /// saved change; None = this host keeps no keybindings (`host_status.keybindings` false).
    fn watch_keybindings(
        &self,
    ) -> Option<tokio::sync::watch::Receiver<Vec<goat2_contracts::KeybindingEntry>>> {
        None
    }
    /// Where the keybindings file lives on this machine, shown in Settings > Shortcuts; None together
    /// with `watch_keybindings`.
    fn keybindings_config_path(&self) -> Option<String> {
        None
    }
    /// Replace this machine's custom keyboard shortcuts (`keybindings_save`; with `if_absent` only when
    /// the file does not exist yet): the rules now saved, or why nothing was written.
    fn save_keybindings(
        &self,
        _rules: Vec<goat2_contracts::KeybindingEntry>,
        _if_absent: bool,
    ) -> Result<Vec<goat2_contracts::KeybindingEntry>, Box<CommandError>> {
        Err(Box::new(command_error(
            Reason::NotAvailable,
            "keyboard shortcuts are not kept by this host",
        )))
    }
    /// Live host-wide computer-use control state, current value and every change.
    fn watch_computer_use_state(
        &self,
    ) -> Option<tokio::sync::watch::Receiver<goat2_contracts::ComputerUseControlState>> {
        None
    }
    /// The open decision items (`subscribe_inbox`, docs/structure/71 I-1), current list (or why it
    /// could not be read) and every change; None = this host serves no inbox.
    fn watch_inbox(
        &self,
    ) -> Option<tokio::sync::watch::Receiver<crate::core::inbox_feed::InboxState>> {
        None
    }
    /// The bot attention feed (`subscribe_attention`, docs/structure/71 I-2): wakes with the newest
    /// event sequence on every new event.
    fn watch_attention(&self) -> tokio::sync::watch::Receiver<u64>;
    /// One page of the attention feed after `sequence` ([AttentionPage]; empty when caught up).
    /// May block on disk (call it from spawn_blocking). Err = the event store cannot be read
    /// (fixed text, retried on the next call).
    fn attention_after(
        &self,
        _sequence: u64,
    ) -> Result<AttentionPage, crate::bot::alerts::AlertsError> {
        Ok(AttentionPage::default())
    }
    /// The live host status (lane C's host_status frame): pressure, disk and admission. None =
    /// this host serves no host status.
    fn host_status(&self) -> Option<HostStatusValue> {
        None
    }
    /// A complete status for subscribers, waiting for an in-progress control apply if needed.
    async fn host_status_for_feed(&self, _local: bool) -> Option<HostStatusValue> {
        self.host_status()
    }
    /// This machine's automatic updates (S2/S3), published to peers in host status so an OpenCodex
    /// Child can follow its Home's switches and the Home's Update dialog shows each machine's
    /// last result. None = this host runs no automatic updates.
    fn auto_update_state(&self) -> Option<goat2_contracts::FleetAutoUpdateState> {
        None
    }
    /// Dev-to-Nightly/Release import availability and one-time prompt state; served on owner
    /// sessions (local UI and owner-paired Pen sockets).
    fn dev_import_status(&self) -> Option<goat2_contracts::DevImportStatus> {
        None
    }
    /// True when this host answers `computer_use_permissions` (C5-38): sent as
    /// `host_status.computerUsePermissions`.
    fn serves_computer_use_permissions(&self) -> bool {
        false
    }
    /// True when this host runs the real computer-use engine and answers `list_computer_use_apps`
    /// and `revoke_computer_use_app` (C5-47): sent as `host_status.computerUseApps`.
    fn serves_computer_use_apps(&self) -> bool {
        false
    }
    /// True when this host answers zero-prompt `list_desktop_apps` for the `@` picker
    /// (PRD G37): sent as `host_status.desktopApps`.
    fn serves_desktop_apps(&self) -> bool {
        false
    }
    /// Whether a person's delete keeps a 7-day recovery receipt: sent as
    /// `host_status.softDeleteReceipts` (None: not reported, as a host before the field).
    fn soft_delete_receipts(&self) -> Option<bool> {
        None
    }
    /// Whether this build can start at least one provider's cloud agents: sent as `host_status.cloudAgents`.
    fn cloud_agents(&self) -> bool {
        false
    }
    /// Whether this host runs the bot model policy: sent as `host_status.botModelPolicy` and
    /// advertised in the mesh hello ([goat2_contracts::BOT_MODEL_POLICY_CAPABILITY]).
    fn bot_model_policy(&self) -> bool {
        false
    }
    /// The latest storage cleanup report, now and on every change (C5-37); None = this host has
    /// no storage cleanup (the feed answers not_available).
    #[allow(clippy::type_complexity)]
    fn watch_storage_cleanup(
        &self,
    ) -> Option<
        tokio::sync::watch::Receiver<
            Option<std::sync::Arc<goat2_contracts::storage_cleanup::StorageCleanupReport>>,
        >,
    > {
        None
    }
    /// The latest storage cleanup run and its progress, now and on every change (lane WC); None =
    /// this host answers cleanup commands only after the run (no `storage_cleanup_run` frames, and
    /// `host_status.storageCleanupBackground` stays false).
    fn watch_storage_cleanup_run(&self) -> Option<StorageCleanupRunWatch> {
        None
    }
    /// Durable artifact changes (GOAT Artifacts P1-B): every committed create, update, promote and
    /// delete. None = this host's artifact store is off (`host_status.artifacts` false and
    /// `subscribe_artifacts` answers not_available).
    fn watch_artifacts(&self) -> Option<tokio::sync::broadcast::Receiver<ArtifactUpdate>> {
        None
    }
    /// Wakes whenever [WsHost::host_status] may have changed.
    fn watch_host_status(&self) -> tokio::sync::watch::Receiver<u64>;
    /// Acquires a RAII guard while a UI/phone client subscribes to fleet feeds (`subscribe_fleet`,
    /// `subscribe_fleet_summary`, `subscribe_fleet_usage`) so Client-Gated Star wakes immediately.
    fn register_fleet_observer(&self) -> Option<Box<dyn std::any::Any + Send + Sync>> {
        None
    }
    /// Whether any UI/phone client currently holds a fleet feed subscription on this host.
    fn has_fleet_observers(&self) -> bool {
        false
    }
    /// The host's markdown-first memory service (Lane MS-H); None = memory not wired.
    fn memory(&self) -> Option<Arc<crate::memory::MemoryService>> {
        None
    }
    /// Live 500ms-debounced memory status snapshots for `subscribe_memory`.
    fn watch_memory_status(
        &self,
    ) -> Option<tokio::sync::watch::Receiver<goat2_contracts::MemoryStatusSnapshot>> {
        None
    }
    /// Live multi-window usage ledger feed (`subscribe_usage`); None = usage ledger not wired.
    fn watch_usage(&self) -> Option<UsageWatch> {
        None
    }
    /// Whether the usage ledger has completed at least one scan (`Some(false)` = cache is cold).
    fn usage_has_scanned(&self) -> Option<bool> {
        None
    }
    /// One-shot multi-window usage ledger query (`query_usage`); None = usage ledger not wired.
    async fn query_usage(&self, refresh: bool) -> Option<goat2_contracts::UsageLedgerSnapshot> {
        let _ = refresh;
        None
    }
    /// A `query_usage` with `machine` (Some: that Pen-linked machine's ledger, read over Pen 2) or
    /// `fleet` (None: this host's ledger and every reachable peer's, merged), with the report naming
    /// the machines the ledger covers (host status `remoteUsageLedger`).
    async fn query_usage_scoped(
        &self,
        machine: Option<goat2_contracts::MachineRef>,
        refresh: bool,
    ) -> Result<
        (
            goat2_contracts::UsageLedgerSnapshot,
            goat2_contracts::UsageLedgerScopeReport,
        ),
        CommandError,
    > {
        crate::usage_scope::query_usage_scoped(
            self.pen_links(),
            self.this_machine(),
            self.query_usage(refresh),
            machine,
            refresh,
        )
        .await
    }
    /// This host's Pen 2 links (None when Pen 2 is off or not wired).
    fn pen_links(&self) -> Option<Arc<crate::pen_links::PenLinks>> {
        None
    }
    /// One-shot host diagnostics snapshot (`GET /diagnostics`, `host.diagnostics`); None when unavailable.
    async fn diagnostics_snapshot(
        &self,
        opts: crate::diagnostics::HostDiagnosticsOptions,
    ) -> Option<crate::diagnostics::HostDiagnosticsSnapshot> {
        let _ = opts;
        None
    }
    /// Builds a host-assembled, double-scrubbed problem report bundle (`POST /diagnostics/problem-report`).
    async fn build_problem_report(
        &self,
        request: crate::diagnostics::ProblemReportRequest,
    ) -> Option<crate::diagnostics::ProblemReportBundle> {
        let _ = request;
        None
    }
    /// Redacts live/vault dynamic secret values held by this host (used by Support Share).
    fn redact_dynamic_secrets(&self, text: &str) -> String {
        text.to_owned()
    }
    /// Resolves the bound device id for an authenticated Pen 2 `pen_node_id`, when known.
    fn peer_device_id(&self, _pen_node_id: &str) -> Option<String> {
        None
    }
    /// Authenticated peer transport for remote read-only UI streams.
    fn peer_dialer(&self) -> Option<Arc<dyn crate::mcp::remote_dispatch::PeerDialer>> {
        None
    }
    /// Forward one thread-scoped remote panel frame (Files, terminal, Git/VCS) to `machine`.
    async fn remote_panel_rpc(
        &self,
        _machine: &goat2_contracts::MachineRef,
        _frame: goat2_contracts::ClientFrame,
    ) -> Result<(serde_json::Value, goat2_contracts::MachineRef), CommandError> {
        Err(command_error(
            Reason::NotAvailable,
            "remote panels are not available on this host",
        ))
    }
    /// Forward one machine-scoped remote settings or provider frame to `machine`.
    async fn remote_settings_rpc(
        &self,
        _machine: &goat2_contracts::MachineRef,
        _frame: goat2_contracts::ClientFrame,
    ) -> Result<(serde_json::Value, goat2_contracts::MachineRef), CommandError> {
        Err(command_error(
            Reason::NotAvailable,
            "remote settings are not available on this host",
        ))
    }
    /// Forward a person's Add project frame (`browse_directory`, `open_project_folder`,
    /// `create_project`) to `machine` (lane RP); its `command_result.value` on success.
    async fn remote_projects_rpc(
        &self,
        _machine: &goat2_contracts::MachineRef,
        _frame: goat2_contracts::ClientFrame,
    ) -> Result<serde_json::Value, CommandError> {
        Err(command_error(
            Reason::NotAvailable,
            "adding a project on another machine is not available on this host",
        ))
    }
    /// A URL of this host for a file of a thread on `machine` (`workspace_asset_url` /
    /// `create_asset_url` with `machine`): that machine mints it, this host serves its bytes (H3).
    async fn remote_asset_url(
        &self,
        _machine: &goat2_contracts::MachineRef,
        _frame: goat2_contracts::ClientFrame,
    ) -> CommandReply {
        Err(command_error(
            Reason::NotAvailable,
            "files of another machine are not available on this host",
        ))
    }
    /// The live fleet snapshot (lane C's fleet frame; stage A: this device alone, lane R-E).
    /// None = not known yet (the feed waits); Err = the feed is off on this host, with the reason.
    /// Wakes with [WsHost::watch_host_status].
    fn fleet(&self) -> Option<Result<goat2_contracts::FleetSnapshot, String>> {
        None
    }
    /// What decides beside the fleet snapshot whether work may move to this machine of the fleet.
    /// None = unknown, and the machine is then never chosen.
    fn offload_target_facts(
        &self,
        _node_id: &str,
    ) -> Option<goat2_host_service::offload_fleet::OffloadTargetFacts> {
        None
    }
    /// Every machine's provider limits for `subscribe_fleet_usage` (lane goat2_p6_fleet_usage):
    /// this machine's providers list and each bound machine's last status, machines without a
    /// reading left out, sorted by node id. None = not known yet (the feed waits); Err = the feed
    /// is off on this host, with the reason. Wakes with [WsHost::watch_host_status] and
    /// [WsHost::watch_providers]. A host that returns Some here also answers
    /// [WsHost::serves_fleet_usage] true.
    fn fleet_usage(&self) -> Option<Result<Vec<goat2_contracts::FleetMachineUsage>, String>> {
        None
    }
    /// `host_status.fleetUsage`: this host serves `subscribe_fleet_usage`.
    fn serves_fleet_usage(&self) -> bool {
        false
    }
    /// `host_status.lanConnections` (docs/design/pen-lan-off.md): None on a host that does not drive Pen's switch, so
    /// the UI shows no switch there.
    fn lan_connections_status(&self) -> Option<goat2_contracts::LanConnectionsStatus> {
        None
    }
    /// Wakes when connections on this network change (a lease, Pen's listener report or advice), so host_status
    /// follows them. None where [Self::lan_connections_status] is None.
    fn watch_lan_connections(&self) -> Option<tokio::sync::watch::Receiver<u64>> {
        None
    }
    /// Remote cards (R-D): what a `subscribe_cards` with `includeRemote` gets besides the local
    /// cards. None = this host holds no remote cards (that subscription then gets local cards only).
    fn remote_cards(&self) -> Option<Arc<goat2_mesh::remote::RemoteCards>> {
        None
    }
    /// This machine's paired phones (R-D): the subscribe_phones feed. None = this host serves no phones.
    fn phones(&self) -> Option<Arc<crate::phones::Phones>> {
        None
    }
    /// The desktop tab relay screen cells use (P3-S); None = this host takes no relay.
    fn screen_relay(&self) -> Option<Arc<crate::screen::relay::TabRelay>> {
        None
    }
    /// The screen cell supervisor: `screen.app({ host })` routing and this machine's own desktop
    /// engine for another machine's remote app calls. None = no desktop automation here.
    fn desktop_screen_supervisor(&self) -> Option<Arc<crate::screen::supervisor::Supervisor>> {
        None
    }
    /// The Chrome MV3 Native Messaging broker handle on this machine, resolved through the screen
    /// supervisor's tab port with zero extra state in `goat2-host-core`.
    fn chrome_bridge_broker(
        &self,
    ) -> Option<goat2_host_screen::chrome_bridge::broker::ChromeBridgeBrokerHandle> {
        self.desktop_screen_supervisor()
            .and_then(|supervisor| supervisor.chrome_bridge_broker())
    }
    /// Unified Personal Extensible Bot Connectors service (Phase 1, Layer 3).
    fn connectors_service(&self) -> Option<Arc<crate::connectors::ConnectorService>> {
        None
    }
    /// The chats here whose Google Workspace mark limits where they may be sent.
    fn google_workspace_marks(&self) -> Vec<goat2_contracts::GoogleWorkspaceMark> {
        Vec::new()
    }
    /// Looks through one marked chat again for a person, and clears what they ask to clear.
    fn review_google_workspace_mark(
        &self,
        _request: &goat2_contracts::GoogleWorkspaceMarkReviewRequest,
    ) -> Result<goat2_contracts::GoogleWorkspaceMarkReview, WorkspaceMarkError> {
        Err(WorkspaceMarkError::Unavailable)
    }
    /// The Google Workspace AI-transfer policy of every receiver on this machine.
    fn google_ai_transfer_states(&self) -> TransferStates {
        TransferStates::default()
    }
    /// Records or withdraws a person's consent for one connector and current fingerprint. Answers with
    /// the state after the change, as the next command does.
    fn set_google_ai_transfer_consent(
        &self,
        _connector_id: &str,
        _fingerprint: &str,
        _consented: bool,
    ) -> Result<goat2_contracts::GoogleAiTransferPolicyState, TransferCommandError> {
        Err(TransferCommandError::Unavailable)
    }
    /// Records or clears a person's word that an instance's current Gemini key is on paid billing.
    fn set_google_ai_transfer_paid_key(
        &self,
        _provider_instance_id: &str,
        _fingerprint: &str,
        _attested: bool,
    ) -> Result<goat2_contracts::GoogleAiTransferPolicyState, TransferCommandError> {
        Err(TransferCommandError::Unavailable)
    }
    /// Live 1st-party channel connection status summaries (Slack, Discord, Telegram) for Connectors Hub.
    fn connector_channel_summaries(&self) -> Vec<goat2_contracts::ConnectorChannelSummary> {
        crate::connectors::catalog::default_channel_summaries(false, false, false)
    }
    /// This host's test-only overflow trigger (the mesh test switch, debug builds only); None everywhere else.
    fn overflow_trigger(&self) -> Option<Arc<crate::ws::OverflowTrigger>> {
        None
    }
    /// This machine's MachineRef (the R-E device id and name), as a peer stream's mesh_hello names it. None = not
    /// known (the peer router then serves no stream).
    fn this_machine(&self) -> Option<goat2_contracts::MachineRef> {
        None
    }
    /// This machine's live heads announcement (Plane ①), carried on `/mesh/host_status`; its `nodeId` is
    /// [WsHost::this_machine]'s. None until the heads are seeded and the machine is known.
    fn live_heads_poke(&self) -> Option<goat2_mesh::live_heads::LiveHeadPoke> {
        None
    }
    /// This machine's whole live heads digest, served on `/mesh/live_heads` and the `live_heads` mux op. None as
    /// for [WsHost::live_heads_poke].
    fn live_heads_digest(&self) -> Option<goat2_mesh::live_heads::LiveHeadDigest> {
        None
    }
    /// Every live heads delta after `(store_epoch, digest_seq)` under this machine's id, oldest first, while the
    /// tracker still keeps them all (the `live_heads` mux op with `liveHeadsSince`). None: answer the whole digest.
    fn live_heads_deltas_since(
        &self,
        _store_epoch: u64,
        _digest_seq: u64,
    ) -> Option<Vec<goat2_mesh::live_heads::LiveHeadDelta>> {
        None
    }
    /// The providers list as it is now, without subscribing (subscribing starts the initial
    /// probes).
    fn current_providers(&self) -> crate::providers::ProviderList {
        None
    }
    /// Record how long the host itself was stalled, so silent-connection checks can ignore it.
    fn stalled_ms_since(&self, since: std::time::Instant) -> u64 {
        let _ = since;
        0
    }
    /// A thread's agent cursor (lane P3-K): the latest snapshot of each live target, then every later
    /// coalesced snapshot. The default is a host without a cursor (empty, already closed).
    fn watch_cursor(
        &self,
        thread_id: &ThreadId,
    ) -> (
        Vec<goat2_contracts::AgentCursorSnapshot>,
        tokio::sync::mpsc::UnboundedReceiver<goat2_contracts::AgentCursorSnapshot>,
    ) {
        let _ = thread_id;
        (Vec::new(), tokio::sync::mpsc::unbounded_channel().1)
    }
    /// The thread's current next-prompt suggestion, sent to a UI subscriber after its replay;
    /// later changes arrive as [crate::api::ThreadLive::PromptSuggestion]. Default: none.
    fn prompt_suggestion(&self, thread_id: &ThreadId) -> Option<goat2_contracts::PromptSuggestion> {
        let _ = thread_id;
        None
    }
    /// The thread's running native subagents and workflows, sent to a UI subscriber after its
    /// replay; later changes arrive as [crate::api::ThreadLive::LiveWork]. Default: none.
    fn live_work(&self, thread_id: &ThreadId) -> Option<Arc<goat2_contracts::ThreadLiveWork>> {
        let _ = thread_id;
        None
    }
    /// Live desktop computer-use preview frames hub (`subscribe_preview_frames`);
    /// `None` when live frame capture is not wired on this host.
    fn preview_frames(&self) -> Option<Arc<crate::cua::live_frames::LiveFramesHub>> {
        None
    }
    /// Live GOAT browser preview frames hub (`subscribe_preview_frames` with `surface: "browser"`);
    /// `None` when live browser frame capture is not wired on this host.
    fn browser_preview_frames(
        &self,
    ) -> Option<Arc<crate::screen::live_frames::BrowserLiveFramesHub>> {
        None
    }
    /// The host's terminals (lane P3-T); `None` = this host serves no terminal frames.
    fn terminals(&self) -> Option<Arc<crate::terminal::TerminalService>> {
        None
    }
    /// Turn checkpoints and Changes tab diffs (lane P3-D); `None` = this host serves no `vcs_*`
    /// frames.
    fn checkpoints(&self) -> Option<Arc<crate::checkpoint::CheckpointService>> {
        None
    }
    /// The host's thread boards (capability [goat2_contracts::BOARD_WS_CAPABILITY]); `None` = this
    /// host serves no board frames.
    fn board(&self) -> Option<Arc<crate::board::HostBoardRuntime>> {
        None
    }
    /// The peer on which this owner launched the member, from the host dispatch ledger.
    fn board_peer_name(&self, _owner: &ThreadId, _thread: &ThreadId) -> Option<String> {
        None
    }
    /// The host resolves trust from the thread's full lineage. Without a resolver, refuse joins.
    fn board_partition(&self, _thread: &ThreadId) -> Option<goat2_contracts::BoardTrustPartition> {
        None
    }
    /// Keep a Hub-owned board write admitted through commit. Ordinary boards need no guard.
    async fn begin_board_write(
        &self,
        _board: &goat2_contracts::BoardId,
    ) -> Result<Option<Box<dyn Send + Sync>>, String> {
        Err("board write admission unavailable".into())
    }
    /// True when `thread`'s mailbox is held (Stop hold, UsageLimit, or blocking human request)
    /// so the 0-token stall monitor should not wake it.
    fn board_thread_held(&self, _thread: &ThreadId) -> bool {
        false
    }
    /// Live board roster status, unread counts, and deterministic 0-token stall diagnosis.
    async fn board_status(
        &self,
        _board: &goat2_contracts::BoardId,
    ) -> crate::board::BoardServiceResult<goat2_contracts::BoardStatusResult> {
        Err(crate::board::BoardServiceError::new(
            goat2_contracts::BoardErrorCode::NotFound,
            "board service unavailable",
        ))
    }
    /// Explicit operator/CLI wake doorbell for a board's owner or a named member.
    async fn board_wake(
        &self,
        _input: goat2_contracts::BoardWakeInput,
    ) -> crate::board::BoardServiceResult<goat2_contracts::BoardWakeResult> {
        Err(crate::board::BoardServiceError::new(
            goat2_contracts::BoardErrorCode::Busy,
            "board wake unavailable on this host",
        ))
    }
    /// Whether the thread still works in its folder: a run, a run start, an open ask or resend, a
    /// worktree being prepared, or live subagents after its run ended (host-core `card_is_busy`).
    /// A host without that runtime state answers true, so a checkpoint file restore refuses.
    fn card_runtime_busy(&self, card: &goat2_contracts::ThreadCard) -> bool {
        let _ = card;
        true
    }
    /// Forge, PR, and local Git actions coordinator (lane P3-G); `None` = this host serves no
    /// forge or Git action frames.
    fn forge(&self) -> Option<Arc<crate::forge::host::ForgeHost>> {
        None
    }
    /// True when this host has a forge service configured and wired (`host_status.forge`).
    fn serves_forge(&self) -> bool {
        false
    }
    /// True when this host serves metadata-only managed secrets WS commands (`list_secrets`,
    /// `create_secret`, `rotate_secret`, `revoke_secret`): sent as `host_status.secrets`.
    /// Live hosts back the managed secrets vault under their internal data directory.
    fn serves_secrets(&self) -> bool {
        self.files_internal_dir().is_some()
    }
    /// True when this host serves the `slack_channel` command (Slack settings plus the Socket Mode
    /// native Slack bridge): sent as `host_status.slackChannel`.
    fn serves_slack_channel(&self) -> bool {
        false
    }
    /// True when this host serves the unified `bot_channel` command (Slack, Discord, Telegram):
    /// sent as `host_status.botChannels`. Default-off (`false`) in Cycle 2.
    fn serves_bot_channels(&self) -> bool {
        false
    }
    /// True when this host serves the loopback sidecar slot ops of `bot_channel`: sent as
    /// `host_status.sidecars`. The unified `bot_channel` command carries them, so a host serves
    /// them exactly when it serves that command.
    fn serves_sidecars(&self) -> bool {
        self.serves_bot_channels()
    }
    /// True when this host resolves remote `@thread` composer context records
    /// (`ComposerContextRecord::Thread.machine`) through cross-host peer reads: sent as
    /// `host_status.remoteThreadContext`.
    fn serves_remote_thread_context(&self) -> bool {
        false
    }
    /// The bot work watchdog runs and tells the person about stalled workers (lane
    /// goat2_p7_host_events S2): sent as `host_status.botStallAlerts`.
    fn serves_bot_stall_alerts(&self) -> bool {
        false
    }
    /// Run-fenced Stop is available on watchdog notices.
    fn serves_bot_stall_stop(&self) -> bool {
        false
    }
    /// The bot work ledger runs and its rows are served (S5): sent as `host_status.botWorkLedger`.
    fn serves_bot_work_ledger(&self) -> bool {
        false
    }
    /// This host answers `ssh_hosts_list`, `ssh_connect` and `ssh_forget` (Add a machine over SSH): sent as
    /// `host_status.sshConnect`.
    fn serves_ssh_connect(&self) -> bool {
        false
    }
    /// This host supports bot proposal review commands.
    fn serves_bot_proposals(&self) -> bool {
        false
    }
    /// This host answers `code_join_start`, `code_join_finish` and `code_join_answer`: sent as
    /// `host_status.codeJoin`.
    fn serves_code_join(&self) -> bool {
        false
    }
    /// This host answers `machine_invite_create` and `machine_join_invite`: sent as
    /// `host_status.machineInvite`.
    fn serves_machine_invite(&self) -> bool {
        false
    }
    /// Machines waiting to join through this one with a code: sent as `host_status.codeJoins` (the host wakes the
    /// status feed when the list changes).
    fn code_joins(&self) -> Vec<goat2_contracts::CodeJoinRequest> {
        Vec::new()
    }
    /// Machines waiting for owner approval to join this account's locked mesh: sent as
    /// `host_status.accountJoinApprovals` to local desktop UI windows only (never phones).
    fn account_join_approvals(&self) -> Vec<goat2_contracts::AccountJoinApprovalRequest> {
        Vec::new()
    }
    /// This host answers `tailnet_peers_list`: sent as `host_status.tailnetPeers`.
    fn serves_tailnet_peers(&self) -> bool {
        false
    }
    /// This host keeps `update_bot.tools` (lane goat2_p7_host_events S1): sent as
    /// `host_status.botTools`.
    fn serves_bot_tools(&self) -> bool {
        false
    }
    /// This host keeps `update_bot.fastRouting` and `update_bot.cachePolicy` and serves
    /// `ThreadCard.cacheKeepWarm` (B-13): sent as `host_status.botTurnEconomy`.
    fn serves_bot_turn_economy(&self) -> bool {
        false
    }
    /// An engine of this host serves B-13 cache keepwarm and expiry compaction: sent as
    /// `host_status.botCacheKeepwarm`.
    fn serves_bot_cache_keepwarm(&self) -> bool {
        false
    }
    /// This host answers `identity_read` and `identity_set` (owner and machine name, first run): sent as
    /// `host_status.machineIdentity`.
    fn serves_machine_identity(&self) -> bool {
        false
    }
    /// Thread files for frames and the URLs that serve them (P3-R asset service); none in hosts
    /// built without it (test doubles).
    fn assets(&self) -> Option<Arc<crate::assets::AssetService>> {
        None
    }

    /// Attachment upload service (C5-36); none in hosts built without it (test doubles).
    fn uploads(&self) -> Option<Arc<crate::assets::uploads::AttachmentUploads>> {
        None
    }

    /// The artifact render service (GOAT Artifacts P1-C), for the routes a phone or the owner's
    /// hosted web reads a render through (ART-UX); none while the store is off or in test doubles.
    fn artifact_render(
        &self,
    ) -> Option<Arc<goat2_host_assets::artifact_render::ArtifactRenderService>> {
        None
    }

    /// The host's files service (lane P3-F): folder listings and open-folder watches. Every host
    /// shares the process's one service; it watches nothing until a Files tab asks.
    fn files(&self) -> Arc<crate::files::FilesService> {
        crate::files::FilesService::shared()
    }
    /// The host's own data folder, which a workspace file read never returns (v1
    /// `isServerInternalPath`: tokens and keys live there). None for a host without one.
    fn files_internal_dir(&self) -> Option<std::path::PathBuf> {
        None
    }
    /// Reserves `client_request_id` for a read served outside the command path (lane P3-F file
    /// reads and asset URLs): a key already used with other arguments, or by another command, is an
    /// `idempotency_conflict`; an identical repeat is allowed and runs again.
    // CommandError passes clippy's 128-byte limit once serde_json/preserve_order is unified (see
    // core/commands.rs).
    #[allow(clippy::result_large_err)]
    async fn reserve_read(
        &self,
        _client_request_id: &str,
        _args: serde_json::Value,
    ) -> Result<(), crate::api::CommandError> {
        Ok(())
    }
    /// A cards subscription's first frames (every card, then `cards_caught_up`) went out. Work
    /// that must not touch the start-up budget starts here (the search backfill, P5-S).
    fn cards_caught_up(&self) {}
    /// Handle one authenticated Pen 2 peer RPC request (`/mesh/rpc`).
    async fn handle_peer_rpc(
        &self,
        peer: &crate::ws::peer::Peer,
        request: crate::mcp::remote_dispatch::PeerRpcRequest,
    ) -> crate::mcp::remote_dispatch::PeerRpcResponse {
        let _ = peer;
        crate::mcp::remote_dispatch::PeerRpcResponse::err(
            request.req_id,
            ErrorCode::Unavailable,
            "not_supported",
            "Remote dispatch RPC is not enabled on this host",
            false,
        )
    }
    /// RPC dispatch with the live authenticated peer policy from the mesh listener.
    async fn handle_peer_rpc_with_access(
        &self,
        peer: &crate::ws::peer::Peer,
        request: crate::mcp::remote_dispatch::PeerRpcRequest,
        _access: &Arc<crate::ws::peer::PeerAccess>,
    ) -> crate::mcp::remote_dispatch::PeerRpcResponse {
        self.handle_peer_rpc(peer, request).await
    }
    /// This machine's OpenCodex Child link supervisor (`opencodex_child_link`, [crate::opencodex_child_link]); None
    /// when this host does not serve it.
    fn opencodex_child_link(&self) -> Option<crate::opencodex_child_link::Handle> {
        None
    }
    /// List Git refs on a remote peer machine (`list_refs` with `machine`).
    async fn remote_list_refs(
        &self,
        _machine: &goat2_contracts::MachineRef,
        _request: crate::vcs_refs::ListRefsRequest,
    ) -> Result<goat2_contracts::VcsListRefsResult, CommandError> {
        Err(command_error(
            Reason::NotAvailable,
            "Remote branch listing is not available on this host",
        ))
    }
    /// Current Remote MCP Connect status, settings, tunnel state, and active grant metadata.
    async fn remote_mcp_status(&self) -> Result<serde_json::Value, RemoteMcpHttpError> {
        Err(RemoteMcpHttpError::not_supported())
    }
    /// The MCP OAuth broker behind `/api/mcp/oauth/*` (W4-5); None leaves those routes unmounted.
    fn mcp_oauth_api(&self) -> Option<std::sync::Arc<dyn crate::mcp_oauth::McpOAuthApi>> {
        None
    }
    /// Whether this host stops Google Workspace data from reaching an AI provider the person did not
    /// allow. True only from a host that enforces it on every send. Reporting the policy, or its
    /// fingerprint, is not enough.
    fn google_ai_transfer_enforced(&self) -> bool {
        false
    }
    /// The confirmed disconnect of Google Workspace connectors.
    fn google_disconnect_api(
        &self,
    ) -> Option<std::sync::Arc<dyn crate::google_disconnect::GoogleDisconnectApi>> {
        None
    }
    /// Loopback channel OAuth callback handler (`/api/channels/oauth/callback`).
    fn channel_oauth_callback_api(&self) -> Option<std::sync::Arc<dyn ChannelOAuthCallbackApi>> {
        None
    }
    /// Update opt-in Remote MCP settings (`enabled`, `defaultScope`, `gatewayUrl`) and reconcile
    /// the outbound WebSocket tunnel immediately.
    async fn remote_mcp_update_settings(
        &self,
        _body: serde_json::Value,
    ) -> Result<serde_json::Value, RemoteMcpHttpError> {
        Err(RemoteMcpHttpError::not_supported())
    }
    /// Mint a new Remote MCP grant via `auth.trygoat.ai` and return `{ grant, token }` once.
    async fn remote_mcp_create_grant(
        &self,
        _body: serde_json::Value,
    ) -> Result<serde_json::Value, RemoteMcpHttpError> {
        Err(RemoteMcpHttpError::not_supported())
    }
    /// Revoke a single Remote MCP grant via `auth.trygoat.ai`.
    async fn remote_mcp_revoke_grant(
        &self,
        _grant_id: &str,
    ) -> Result<serde_json::Value, RemoteMcpHttpError> {
        Err(RemoteMcpHttpError::not_supported())
    }
    /// Revoke all Remote MCP grants for this host and immediately tear down any active tunnel.
    async fn remote_mcp_revoke_all(&self) -> Result<serde_json::Value, RemoteMcpHttpError> {
        Err(RemoteMcpHttpError::not_supported())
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
    pub mode: Option<goat2_contracts::WidgetDisplayMode>,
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
        request: goat2_contracts::OrchestrationRequest,
    ) -> Result<goat2_contracts::CommandValue, goat2_contracts::CommandError>;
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
pub fn thread_groups_not_served() -> goat2_contracts::CommandError {
    command_error(Reason::NotAvailable, "this host keeps no thread groups")
}

/// What the MCP module needs from the host. The MCP module owns the registry, `goat_describe`,
/// argument decoding, `clientRequestId` reservation and the HTTP/auth layer; the host owns the
/// effects. Every method returns the v1 three-shape envelope.
#[async_trait]
pub trait McpHost: Send + Sync + 'static {
    /// Held for one MCP tool call: the host counts it as busy (SB-06, its stall ticker runs while
    /// calls do). None: nothing is counted.
    fn call_busy(&self) -> Option<Box<dyn std::any::Any + Send>> {
        None
    }
    /// Sees what a read tool is about to hand its caller, so a thread that is shown another
    /// thread's private connector content counts as holding it.
    fn note_read_result(&self, _caller: &Caller, _value: &serde_json::Value) {}
    /// Whether bot proposal tools are enabled on this host.
    fn bot_proposals_enabled(&self) -> bool {
        false
    }
    /// Whether any screen surface (computer use, agent browser access or agent device access) is
    /// on for agents. When all three are off, goat_screen_run leaves tools/list and goat_describe
    /// hides screen.run, so an agent pays 0 bytes for surfaces it cannot use; a direct call keeps
    /// its per-surface refusal. The default keeps the screen tools listed.
    async fn screen_tools_enabled(&self) -> bool {
        true
    }
    /// Whether the durable artifact store is open, which turns the `artifact.*` tools on (GOAT
    /// Artifacts P1-B; switch `GOAT2_ARTIFACTS_STORE`).
    fn artifacts_enabled(&self) -> bool {
        false
    }
    /// The Slack tool tiers (`slack.*`, [goat2_contracts::SlackToolTier]) this host's Slack
    /// connection turns on for agents. The default, all off, keeps every Slack tool out of
    /// `tools/list`, goat_describe and calls.
    fn slack_tool_gate(&self, _caller: Option<&Caller>) -> goat2_contracts::SlackToolGate {
        goat2_contracts::SlackToolGate::default()
    }
    /// The Discord tools (`discord.*`) this host's Discord connections turn on for agents; the
    /// default keeps every Discord tool out of listings, goat_describe and calls.
    fn discord_tool_gate(&self) -> goat2_contracts::DiscordToolGate {
        goat2_contracts::DiscordToolGate::default()
    }
    /// The Telegram tools (`telegram.*`) this host's Telegram connections turn on for agents; the
    /// default keeps every Telegram tool out of listings, goat_describe and calls.
    fn telegram_tool_gate(&self) -> goat2_contracts::TelegramToolGate {
        goat2_contracts::TelegramToolGate::default()
    }
    /// Resolve a bearer token. `None` = unknown or revoked token (HTTP 401).
    fn grant(&self, token: &str) -> Option<McpGrant>;
    /// What a local call may act as that signed in as `client` and named the turn `goat_turn`
    /// ([crate::mcp::aside_turns]).
    fn aside_turn_grant(
        &self,
        _client: &crate::auth::ClientTokenGrant,
        _goat_turn: &str,
    ) -> AsideTurnMatch {
        AsideTurnMatch::NotRunning
    }
    /// Whether an Aside turn runs that `client` could act as, had it named it.
    fn aside_turn_open_to(&self, _client: &crate::auth::ClientTokenGrant) -> bool {
        false
    }
    /// What `tools/list` shows an Aside that signed in as `client`. It never depends on a running turn, as Aside keeps
    /// one list for all its conversations. None: the list of every outside client.
    fn aside_tool_list(&self, _client: &crate::auth::ClientTokenGrant) -> Option<AsideToolList> {
        None
    }
    /// Where keyed call outcomes are kept across restarts (`<dataDir>/mcp-keys/mcp-keys.sqlite`); None
    /// keeps them in memory for this start only.
    fn data_dir(&self) -> Option<std::path::PathBuf> {
        None
    }
    /// Keep one tool answer of the thread as the file `name` in its scratch folder, under the thread
    /// store's write gate, and answer the path. The caller removed secrets from `text` first
    /// ([McpHost::redact_untrusted_value]). Blocking. None: nothing was kept.
    fn write_tool_output(
        &self,
        _thread: &ThreadId,
        _name: &str,
        _text: &str,
    ) -> Option<std::path::PathBuf> {
        None
    }
    /// Redact host vault secrets and live approval values from an untrusted JSON value before
    /// returning it over MCP resource reads (`goat://mcp/events*`, etc.).
    fn redact_untrusted_value(&self, _value: &mut serde_json::Value) {}
    /// From now until the host stops, a cell of this thread may return memory text or the reply to a
    /// request sent with a secret: [McpHost::save_long_output] keeps nothing of it.
    fn mark_private_cells(&self, _thread: &ThreadId) {}
    /// Keeps the whole of a tool output that is too long to show, where this thread's agent can read
    /// it. None when it may not read this machine's files, or nothing was saved.
    fn save_long_output(
        &self,
        _thread: &ThreadId,
        _text: &str,
    ) -> Option<goat2_host_kit::output_spill::SavedOutput> {
        None
    }
    /// Live shared asset service for persisting generated media blobs under the host's index lock.
    fn asset_service(&self) -> Option<Arc<goat2_host_assets::assets::AssetService>> {
        None
    }
    /// Resolved workspace root and runtime mode for the calling thread.
    async fn media_caller_context(&self, _caller: &Caller) -> Option<MediaCallerContext> {
        None
    }
    /// The host's own keyed-record store, shared with its commands; None opens one from
    /// [McpHost::data_dir] for the MCP router alone (tests).
    fn keys(&self) -> Option<crate::mcp::keys::KeysHandle> {
        None
    }
    /// True for a path whose handler settles its own keyed-call reservation in its domain's
    /// transaction (state_in, then admit_in with its accepted answer, later complete_in /
    /// unknown_in / release_in): the MCP router reserves the key, never settles it and keeps no
    /// answer in memory, so retries read the store. No effect may start before the admission
    /// commits, and the admission (or a settlement) must commit before the handler returns: a
    /// row still running then is settled by the router as an early refusal. A waiter may hear
    /// outcome_unknown (the router could not confirm the row) and a later retry the admitted
    /// answer: unknown is never a claim that nothing ran.
    fn settles_own_key(&self, path: &str) -> bool {
        let _ = path;
        false
    }
    /// The caller for a grant: the thread's active run now. Refuses (no effect) when no run is
    /// active, or when the process or host generation is old.
    async fn caller(&self, grant: &McpGrant) -> Result<Caller, SurfaceError>;
    /// Returns `true` when the calling thread is in read-only Plan mode.
    async fn is_plan_mode(&self, caller: &Caller) -> bool {
        let _ = caller;
        false
    }
    /// Whether the calling thread is currently in read-only Plan mode.
    async fn caller_in_plan_mode(&self, _caller: &Caller) -> bool {
        false
    }
    /// Whether this thread runs behind the Vault fence, or will when it starts.
    async fn thread_runs_fenced(&self, _thread: &str) -> bool {
        false
    }
    /// The Pool brain fence of one non-read call (`GOAT2_POOL=1`): the MCP router asks it for every
    /// tool whose registry `effect` is not `read` (the `code.run` and `surface.call` containers
    /// excepted: each call inside them comes back through the router), after the Plan guard and
    /// before any authorization, key reservation or effect. A refusal is returned as is and
    /// nothing runs. The host refuses the Pool's main bot unless this machine holds the Pool's
    /// brain under a quorum-confirmed fence; every other caller, and every caller with the Pool
    /// off, passes.
    #[allow(clippy::result_large_err)]
    async fn brain_fence(&self, caller: &Caller, path: &str) -> Result<(), SurfaceResult> {
        let _ = (caller, path);
        Ok(())
    }
    /// The end of the brain permit the last [McpHost::brain_fence] of this caller confirmed, when
    /// the call is gated: the router runs the handler inside
    /// [crate::brain_deadline::CALL_BRAIN_DEADLINE] so a mutation after a wait is checked against
    /// it. None when not gated; refused when the permit is already gone.
    #[allow(clippy::result_large_err)]
    fn brain_deadline(
        &self,
        caller: &Caller,
    ) -> Result<Option<crate::brain_deadline::BrainDeadline>, SurfaceResult> {
        let _ = caller;
        Ok(None)
    }
    /// Whether what `thread` holds may go to a receiver other than its own model (a provider
    /// instance or a reserved voice or media id).
    fn may_send_thread_to(&self, thread: &goat2_contracts::ThreadId, receiver: &str) -> bool {
        let _ = (thread, receiver);
        false
    }
    /// The result of `path` as the calling thread's model may see it: text of threads holding Google
    /// Workspace data is left out when the model may not receive it.
    async fn screen_tool_result(
        &self,
        grant: &McpGrant,
        path: &str,
        args: &serde_json::Value,
        value: serde_json::Value,
    ) -> serde_json::Value {
        let _ = (grant, path, args);
        value
    }
    /// Admit one screen request from the active caller.
    async fn screen_run(
        &self,
        caller: &Caller,
        args: goat2_contracts::ScreenRunRequest,
        screen_capable: bool,
    ) -> SurfaceResult;
    async fn thread_start(&self, caller: &Caller, args: ThreadStartMcpInput) -> SurfaceResult;
    async fn thread_send(&self, caller: &Caller, args: ThreadSendArgs) -> SurfaceResult;
    async fn workspace_list(&self, caller: &Caller, args: WorkspaceListArgs) -> SurfaceResult;
    async fn workspace_read(&self, caller: &Caller, args: WorkspaceReadArgs) -> SurfaceResult;
    async fn workspace_search(&self, caller: &Caller, args: WorkspaceSearchArgs) -> SurfaceResult;
    async fn authorize_workspace_write(
        &self,
        caller: &Caller,
        args: &WorkspaceWriteArgs,
    ) -> Result<(), SurfaceError>;
    async fn workspace_write(&self, caller: &Caller, args: WorkspaceWriteArgs) -> SurfaceResult;
    async fn worktree_list(&self, caller: &Caller, args: WorktreeListArgs) -> SurfaceResult;
    async fn worktree_inventory(
        &self,
        caller: &Caller,
        args: WorktreeInventoryArgs,
    ) -> SurfaceResult;
    async fn authorize_worktree_remove(
        &self,
        caller: &Caller,
        args: &WorktreeRemoveArgs,
    ) -> Result<(), SurfaceError>;
    async fn worktree_remove(&self, caller: &Caller, args: WorktreeRemoveArgs) -> SurfaceResult;
    async fn authorize_worktree_cleanup(
        &self,
        caller: &Caller,
        args: &WorktreeCleanupArgs,
    ) -> Result<(), SurfaceError>;
    async fn worktree_cleanup(&self, caller: &Caller, args: WorktreeCleanupArgs) -> SurfaceResult;
    async fn project_list(&self, caller: &Caller, args: ProjectListArgs) -> SurfaceResult;
    async fn provider_list(&self, caller: &Caller, args: ProviderListArgs) -> SurfaceResult;
    async fn provider_diagnose(
        &self,
        _caller: &Caller,
        _args: ProviderDiagnoseArgs,
    ) -> SurfaceResult {
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "not_supported",
            "provider.diagnose is not supported here",
            false,
        )
    }
    async fn provider_addable_list(
        &self,
        _caller: &Caller,
        _args: ProviderAddableListArgs,
    ) -> SurfaceResult {
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "not_supported",
            "provider.addable_list is not supported here",
            false,
        )
    }
    /// Authorize a keyed `terminal.*` mutation (`terminal:operate` grant + handle ownership check)
    /// before the MCP router reserves `clientRequestId`. Returns `Err(SurfaceResult)` directly so
    /// `needs_human` (pending person-only dock approval) or `capability_denied` never burns the key.
    #[allow(clippy::result_large_err)]
    async fn authorize_terminal_operate(
        &self,
        caller: &Caller,
        path: &str,
        handle: Option<&str>,
    ) -> Result<(), SurfaceResult>;
    async fn terminal_list(&self, caller: &Caller, args: TerminalListArgs) -> SurfaceResult;
    async fn terminal_read(&self, caller: &Caller, args: TerminalReadArgs) -> SurfaceResult;
    async fn terminal_open(&self, caller: &Caller, args: TerminalOpenArgs) -> SurfaceResult;
    async fn terminal_write(&self, caller: &Caller, args: TerminalWriteArgs) -> SurfaceResult;
    async fn terminal_clear(&self, caller: &Caller, args: TerminalHandleKeyedArgs)
    -> SurfaceResult;
    async fn terminal_restart(
        &self,
        caller: &Caller,
        args: TerminalHandleKeyedArgs,
    ) -> SurfaceResult;
    async fn terminal_close(&self, caller: &Caller, args: TerminalHandleKeyedArgs)
    -> SurfaceResult;
    async fn project_read(
        &self,
        caller: &Caller,
        args: goat2_contracts::ProjectReadInput,
    ) -> SurfaceResult;
    async fn authorize_project_create(
        &self,
        caller: &Caller,
        args: &ProjectCreateArgs,
    ) -> Result<(), SurfaceError>;
    async fn project_create(&self, caller: &Caller, args: ProjectCreateArgs) -> SurfaceResult;
    async fn authorize_project_update(
        &self,
        caller: &Caller,
        args: &ProjectUpdateArgs,
    ) -> Result<(), SurfaceError>;
    async fn project_update(&self, caller: &Caller, args: ProjectUpdateArgs) -> SurfaceResult;
    async fn thread_read(&self, caller: &Caller, args: ThreadReadArgs) -> SurfaceResult;
    async fn thread_turn_diff(&self, caller: &Caller, args: ThreadTurnDiffArgs) -> SurfaceResult;
    /// A remote surface path (`goat2_host_peer::remote_surface`: a thread's diff, workspace,
    /// worktree or pull requests, or the schedules) whose `host` (`machine` on `pull_request.list`)
    /// names another machine: that machine's answer. `None` runs the call here (no such argument,
    /// or it names this machine). Called after the call's gates and key reservation.
    async fn surface_remote(
        &self,
        _caller: &Caller,
        _path: &str,
        _args: &serde_json::Value,
    ) -> Option<SurfaceResult> {
        None
    }
    async fn thread_list(&self, caller: &Caller, args: ThreadListArgs) -> SurfaceResult;
    async fn thread_wait(&self, caller: &Caller, args: ThreadWaitArgs) -> SurfaceResult;
    /// Returns true when an omitted-`host` `thread.wait` will auto-route to a remote peer launched
    /// by `caller`, so the MCP edge grants remote timeout headroom.
    fn thread_wait_uses_remote_host(&self, _caller: &Caller, _thread_id: &ThreadId) -> bool {
        false
    }
    /// `thread.replies_inbox` (lane goat2_mcp_reply_delivery S3): the outside MCP client's replies after
    /// its cursor.
    async fn thread_replies_inbox(
        &self,
        _caller: &Caller,
        _args: crate::api::ThreadRepliesInboxArgs,
    ) -> SurfaceResult {
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "not_supported",
            "the reply inbox is not available on this host",
            false,
        )
    }
    async fn mailbox_register(
        &self,
        _caller: &Caller,
        _args: crate::api::MailboxRegisterArgs,
    ) -> SurfaceResult {
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "not_supported",
            "external mailboxes are not available on this host",
            false,
        )
    }
    async fn mailbox_send(
        &self,
        _caller: &Caller,
        _args: crate::api::MailboxSendArgs,
    ) -> SurfaceResult {
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "not_supported",
            "external mailboxes are not available on this host",
            false,
        )
    }
    async fn mailbox_read(
        &self,
        _caller: &Caller,
        _args: crate::api::MailboxReadArgs,
    ) -> SurfaceResult {
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "not_supported",
            "external mailboxes are not available on this host",
            false,
        )
    }
    async fn mailbox_wait(
        &self,
        _caller: &Caller,
        _args: crate::api::MailboxWaitArgs,
    ) -> SurfaceResult {
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "not_supported",
            "external mailboxes are not available on this host",
            false,
        )
    }
    async fn mailbox_close(
        &self,
        _caller: &Caller,
        _args: crate::api::MailboxCloseArgs,
    ) -> SurfaceResult {
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "not_supported",
            "external mailboxes are not available on this host",
            false,
        )
    }
    /// S3: an outside MCP client's keyed `thread.send` answer as the edge hands it out, a replayed one
    /// included (a retry after a lost answer or a host restart never reaches `thread_send`): watches the
    /// message for the client's reply inbox again when nothing does and sets `inbox` to where its
    /// reply stands. Hosts without an inbox return the answer as it is.
    async fn refresh_send_inbox(&self, _caller: &Caller, result: SurfaceResult) -> SurfaceResult {
        result
    }
    /// `resources/read goat://threads/<id>/replies` (lane goat2_mcp_reply_delivery S2): the thread's
    /// [goat2_contracts::ThreadRepliesSnapshot], under `thread.read`'s authorization.
    async fn thread_replies_read(&self, _caller: &Caller, _thread_id: ThreadId) -> SurfaceResult {
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "not_supported",
            "thread replies are not available on this host",
            false,
        )
    }
    /// `subscriptions/listen` on a thread's replies resource: a receiver that yields once per change
    /// (a run start or end, a request opened or answered; a burst coalesces into one), until the receiver is dropped.
    /// Same authorization as [McpHost::thread_replies_read].
    fn thread_replies_watch(
        &self,
        _caller: &Caller,
        _thread_id: &ThreadId,
    ) -> Result<tokio::sync::mpsc::Receiver<()>, Box<SurfaceError>> {
        Err(Box::new(SurfaceError::new(
            ErrorCode::Unavailable,
            "not_supported",
            "thread replies are not available on this host",
            false,
        )))
    }
    async fn thread_stop(&self, caller: &Caller, args: ThreadStopArgs) -> SurfaceResult;
    async fn authorize_thread_interrupt(
        &self,
        caller: &Caller,
        args: &ThreadInterruptArgs,
    ) -> Result<(), SurfaceError>;
    async fn thread_interrupt(&self, caller: &Caller, args: ThreadInterruptArgs) -> SurfaceResult;
    /// Refuses a `thread.resend` the caller may not make before its key is reserved, with the
    /// same error the execution would give.
    async fn authorize_thread_resend(
        &self,
        caller: &Caller,
        args: &ThreadResendArgs,
    ) -> Result<(), SurfaceError>;
    /// `thread.resend`: answer a thread's pending "The engine could not start. Retry or drop?".
    async fn thread_resend(&self, caller: &Caller, args: ThreadResendArgs) -> SurfaceResult;
    async fn report_result(&self, caller: &Caller, args: ReportResultArgs) -> SurfaceResult;
    async fn user_send(&self, caller: &Caller, args: UserSendArgs) -> SurfaceResult;
    async fn request_ask(&self, caller: &Caller, args: RequestAskArgs) -> SurfaceResult;
    /// `html.render` (P3-R): publish a page into the caller's own thread.
    async fn html_render(&self, caller: &Caller, args: HtmlRenderArgs) -> SurfaceResult;
    async fn html_list(&self, caller: &Caller, args: HtmlListArgs) -> SurfaceResult;
    /// Read a request from the caller thread's durable store, independently of its actor/run.
    async fn handoff_read(
        &self,
        thread: &ThreadId,
        handoff_id: &str,
    ) -> Result<HandoffObservation, SurfaceError>;
    /// Read-only authorization: does not use a key or cause an effect, and refuses with the
    /// same error the execution check in thread_organize would. A retry authorized at
    /// admission may receive the already-admitted result; a revocation after admission does
    /// not retract it.
    async fn authorize_thread_organize(
        &self,
        caller: &Caller,
        args: &goat2_contracts::ThreadOrganizeInput,
    ) -> Result<(), SurfaceError>;
    /// Organize the caller's own thread or child.
    async fn thread_organize(
        &self,
        caller: &Caller,
        args: goat2_contracts::ThreadOrganizeInput,
    ) -> SurfaceResult;
    /// Change an existing thread's model and/or reasoning options while keeping its conversation
    /// and worktree (`thread.set_model`).
    async fn thread_set_model(&self, caller: &Caller, args: ThreadSetModelArgs) -> SurfaceResult {
        let _ = (caller, args);
        SurfaceResult::err(
            ErrorCode::FailedPrecondition,
            "not_available",
            "thread.set_model is not available on this host",
            false,
        )
    }
    async fn authorize_thread_fork(
        &self,
        caller: &Caller,
        args: &ThreadForkArgs,
    ) -> Result<(), SurfaceError>;
    async fn thread_fork(&self, caller: &Caller, args: ThreadForkArgs) -> SurfaceResult;
    async fn authorize_thread_merge_back(
        &self,
        caller: &Caller,
        args: &ThreadMergeBackArgs,
    ) -> Result<(), SurfaceError>;
    async fn thread_merge_back(&self, caller: &Caller, args: ThreadMergeBackArgs) -> SurfaceResult;
    /// Open decisions and questions of the caller and its workers (`decision.list`).
    async fn decision_list(
        &self,
        caller: &Caller,
        args: crate::bot::decisions::DecisionListArgs,
    ) -> SurfaceResult {
        let _ = (caller, args);
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "not_supported",
            "no decisions here",
            false,
        )
    }
    /// One open decision (`decision.read`).
    async fn decision_read(
        &self,
        caller: &Caller,
        args: crate::bot::decisions::DecisionReadArgs,
    ) -> SurfaceResult {
        let _ = (caller, args);
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "not_supported",
            "no decisions here",
            false,
        )
    }
    /// Answer a worker's decision or question (`decision.answer`).
    async fn decision_answer(
        &self,
        caller: &Caller,
        args: goat2_contracts::DecisionAnswerInput,
    ) -> SurfaceResult {
        let _ = (caller, args);
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "not_supported",
            "no decisions here",
            false,
        )
    }
    /// Hand a worker's open item to the person (`decision.escalate`).
    async fn decision_escalate(
        &self,
        caller: &Caller,
        args: goat2_contracts::DecisionEscalateInput,
    ) -> SurfaceResult {
        let _ = (caller, args);
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "not_supported",
            "no decisions here",
            false,
        )
    }
    /// A bot reads its notes.
    async fn bot_notes_read(&self, caller: &Caller, args: BotNotesReadArgs) -> SurfaceResult {
        let _ = (caller, args);
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "not_supported",
            "no bot notes here",
            false,
        )
    }
    async fn bot_wait_until(&self, caller: &Caller, args: BotWaitUntilArgs) -> SurfaceResult {
        let _ = (caller, args);
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "not_supported",
            "no bot waits here",
            false,
        )
    }
    async fn bot_list_waits(&self, caller: &Caller, args: BotListWaitsArgs) -> SurfaceResult {
        let _ = (caller, args);
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "not_supported",
            "no bot waits here",
            false,
        )
    }
    async fn bot_cancel_wait(&self, caller: &Caller, args: BotCancelWaitArgs) -> SurfaceResult {
        let _ = (caller, args);
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "not_supported",
            "no bot waits here",
            false,
        )
    }
    /// A bot reads pending proposals.
    async fn bot_proposals(&self, caller: &Caller, args: BotProposalsArgs) -> SurfaceResult {
        let _ = (caller, args);
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "not_supported",
            "no bot proposals here",
            false,
        )
    }
    /// A bot proposes a member bot for review.
    async fn bot_propose(&self, caller: &Caller, args: BotProposeArgs) -> SurfaceResult {
        let _ = (caller, args);
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "not_supported",
            "no bot proposals here",
            false,
        )
    }
    /// A bot saves or corrects a note.
    async fn bot_notes_change(&self, caller: &Caller, args: BotNotesChangeArgs) -> SurfaceResult {
        let _ = (caller, args);
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "not_supported",
            "no bot notes here",
            false,
        )
    }
    /// The main bot makes its proactive messages quieter because the person asked.
    async fn bot_proactive_update(
        &self,
        caller: &Caller,
        args: BotProactiveUpdateArgs,
    ) -> SurfaceResult {
        let _ = (caller, args);
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "not_supported",
            "no proactive bot here",
            false,
        )
    }
    /// `handoff.create` / `request_secret` (`goat_handoff_create`): open or collect a value-free
    /// secret request card in the caller's thread.
    async fn handoff_create(
        &self,
        caller: &Caller,
        args: goat2_contracts::RequestSecretInput,
    ) -> SurfaceResult {
        let _ = (caller, args);
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "not_supported",
            "secret handoffs are not supported here",
            false,
        )
    }
    /// `handoff.withdraw` / `goat_handoff_withdraw`: withdraw an open request this thread asked for.
    async fn handoff_withdraw(&self, caller: &Caller, args: HandoffWithdrawArgs) -> SurfaceResult {
        let _ = (caller, args);
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "not_supported",
            "handoff withdrawal is not supported here",
            false,
        )
    }
    /// `queued_run.start`: ok `{accepted: true, threadId, queuedRunId, runId}` (`runId` null
    /// while the run waits for a slot), or an error whose `reason` is the refusal. Keyed by
    /// `clientRequestId` once the path's catalog entry carries `idempotency: "key"`.
    async fn authorize_queued_run_start(
        &self,
        caller: &Caller,
        args: &QueuedRunStartArgs,
    ) -> Result<(), SurfaceError>;
    async fn queued_run_start(&self, caller: &Caller, args: QueuedRunStartArgs) -> SurfaceResult;
    /// Read-only: the upload is the calling thread's (its card exists). Refuses as the execution
    /// would; no key is used and nothing is written.
    async fn authorize_attachment_prepare_upload(
        &self,
        caller: &Caller,
        args: &AttachmentPrepareUploadArgs,
    ) -> Result<(), SurfaceError>;
    /// `attachment.prepare_upload`: an upload URL in the calling thread's upload record, made by
    /// this caller; the record keeps the key, so the same key and arguments answer the same claim.
    async fn attachment_prepare_upload(
        &self,
        caller: &Caller,
        args: AttachmentPrepareUploadArgs,
    ) -> SurfaceResult;
    /// `attachment.deliver`: copy files of this machine into the calling thread and attach them to
    /// the running turn's reply.
    async fn attachment_deliver(
        &self,
        caller: &Caller,
        args: AttachmentDeliverArgs,
    ) -> SurfaceResult;
    /// `attachment.pending_list`: the caller's unsent uploads, without URLs.
    async fn attachment_pending_list(
        &self,
        caller: &Caller,
        args: AttachmentPendingListArgs,
    ) -> SurfaceResult;
    /// `attachment.discard`: remove one of the caller's unsent uploads.
    async fn attachment_discard(
        &self,
        caller: &Caller,
        args: AttachmentDiscardArgs,
    ) -> SurfaceResult;
    /// Validate the caller and target without delivering. Cross-thread targets use thread.send's
    /// authorization during the send effect.
    async fn authorize_thread_send_attachments(
        &self,
        caller: &Caller,
        args: &ThreadSendAttachmentsArgs,
    ) -> Result<(), SurfaceError>;
    /// `thread.send_attachments`: same-thread sends use the person's send_input path; cross-thread
    /// sends copy the caller's uploads through thread.send's attachment path.
    async fn thread_send_attachments(
        &self,
        caller: &Caller,
        args: ThreadSendAttachmentsArgs,
    ) -> SurfaceResult;
    /// `host.status` (`goat_host_status`): live local and Pen 2 remote host capacity, metrics, and placement.
    async fn mcp_host_status(&self, caller: &Caller, args: HostStatusArgs) -> SurfaceResult {
        let _ = (caller, args);
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "not_supported",
            "host.status is not supported here",
            false,
        )
    }
    /// The diagnostics service whose storage guard answers `storage.usage` and `storage.clean`
    /// (scan, consent tickets, the host.jsonl audit line); None = not available on this host.
    fn storage_diagnostics(&self) -> Option<crate::diagnostics::HostDiagnostics> {
        None
    }
    /// `host.diagnostics` (`goat_host_diagnostics`): read-only local host health, stalls, strays,
    /// storage usage, and structured redacted `host.jsonl` tail.
    async fn mcp_host_diagnostics(
        &self,
        caller: &Caller,
        args: HostDiagnosticsArgs,
    ) -> SurfaceResult {
        let _ = (caller, args);
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "not_supported",
            "host.diagnostics is not supported here",
            false,
        )
    }
    /// A person's `offload_thread` or `delete_finished_threads` for a thread of this machine: answers
    /// with `threadOffload` or `threadCleanup`.
    async fn person_thread_command(
        &self,
        _frame: goat2_contracts::ClientFrame,
    ) -> Result<goat2_contracts::CommandValue, goat2_contracts::CommandError> {
        Err(command_error(
            Reason::NotAvailable,
            "this host cannot do that",
        ))
    }
    /// Host start: continues or ends the thread moves the last process left open.
    fn resume_thread_moves(&self) {}
    /// `thread.launch`: create and optionally start a top-level thread locally or on a remote Pen 2 peer.
    async fn thread_launch(&self, caller: &Caller, args: ThreadLaunchArgs) -> SurfaceResult {
        let _ = (caller, args);
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "not_supported",
            "thread.launch is not supported here",
            false,
        )
    }
    /// `task.create`: delegate a bounded task locally or to a remote Pen 2 peer.
    async fn task_create(&self, caller: &Caller, args: TaskCreateArgs) -> SurfaceResult {
        let _ = (caller, args);
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "not_supported",
            "task.create is not supported here",
            false,
        )
    }
    /// `thread.status`: read a thread's run phase and activity locally or on a remote Pen 2 peer.
    async fn thread_status(&self, caller: &Caller, args: ThreadStatusArgs) -> SurfaceResult {
        let _ = (caller, args);
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "not_supported",
            "thread.status is not supported here",
            false,
        )
    }
    /// `origin.report`: send a report back to this thread's remote origin or local launcher.
    async fn origin_report(&self, caller: &Caller, args: OriginReportArgs) -> SurfaceResult {
        let _ = (caller, args);
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "not_supported",
            "origin.report is not supported here",
            false,
        )
    }
    /// `artifact.pull`: one file of a thread on a linked machine into this thread's `artifacts/`.
    async fn artifact_pull(&self, caller: &Caller, args: ArtifactPullArgs) -> SurfaceResult {
        let _ = (caller, args);
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "not_supported",
            "artifact.pull is not supported here",
            false,
        )
    }
    /// `artifact.push`: one file of this thread into a thread's `artifacts/` on a linked machine.
    async fn artifact_push(&self, caller: &Caller, args: ArtifactPushArgs) -> SurfaceResult {
        let _ = (caller, args);
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "not_supported",
            "artifact.push is not supported here",
            false,
        )
    }
    /// Pre-key authorization for destructive control-plane writes (`settings.write`):
    /// allowed directly inside `full-access` (except `machine.trust`, which always requires
    /// explicit person approval for the exact `penNodeId:deviceId` target); otherwise raises an
    /// inline dock approval popup and returns `Err(SurfaceResult::NeedsHuman { .. })` without
    /// burning `clientRequestId`.
    #[allow(clippy::result_large_err)]
    async fn authorize_control_write(
        &self,
        caller: &Caller,
        path: &str,
        target: Option<&str>,
    ) -> Result<(), SurfaceResult> {
        let _ = (caller, path, target);
        Ok(())
    }
    /// Pre-authorization policy and sanitizer validation for appearance writes
    /// (`appearance.theme_set`, `machine.color_set`): checks `enableAgentThemeWrites` and CSS/color
    /// validation BEFORE prompting a person for `settings.write` approval or reserving
    /// `clientRequestId`.
    #[allow(clippy::result_large_err)]
    async fn precheck_appearance_write(
        &self,
        caller: &Caller,
        path: &str,
        args: &serde_json::Value,
    ) -> Result<(), SurfaceResult> {
        let _ = (caller, path, args);
        Ok(())
    }
    /// Pre-authorization host-state validation for extended control-plane writes (`bot.create`,
    /// `bot.update`, `skill.set_enabled`): verifies bot existence, Main Bot face invariants,
    /// enabled provider/model selection, and skill validity BEFORE opening a person approval card
    /// or reserving `clientRequestId`.
    #[allow(clippy::result_large_err)]
    async fn precheck_control_extended_write(
        &self,
        caller: &Caller,
        path: &str,
        args: &serde_json::Value,
    ) -> Result<(), SurfaceResult> {
        let _ = (caller, path, args);
        Ok(())
    }
    /// Pre-key authorization for extra-dispatch writes (`pull_request.link`,
    /// `queue.{edit,cancel,reorder,resume}`, `review_findings.record`, `task.cancel`): validates
    /// arguments and target ownership, then enforces `ApprovalRequired` capability approval
    /// without burning `clientRequestId`.
    #[allow(clippy::result_large_err)]
    async fn authorize_extra_write(
        &self,
        caller: &Caller,
        path: &str,
        args: &serde_json::Value,
    ) -> Result<(), SurfaceResult> {
        let _ = (caller, path, args);
        Ok(())
    }
    /// Pre-key authorization for destructive scheduled task writes (`schedule.create`,
    /// `schedule.update`, `schedule.delete`, `schedule.run`): enforces run fence, hard-blocks
    /// recursive `schedule.create` from scheduled task runs, enforces privilege ceilings, and
    /// opens an inline dock approval request for `ApprovalRequired` callers without burning
    /// `clientRequestId`. `event_driven`: the call asks for a webhook or app event trigger, which
    /// only the person may set up.
    #[allow(clippy::result_large_err)]
    async fn authorize_schedule_write(
        &self,
        caller: &Caller,
        path: &str,
        target_task_id: Option<&str>,
        mutates_execution: bool,
        event_driven: bool,
    ) -> Result<(), SurfaceResult> {
        let _ = (
            caller,
            path,
            target_task_id,
            mutates_execution,
            event_driven,
        );
        Ok(())
    }
    /// `environment.settings_read`: read host settings (redacted; person-only values omitted).
    async fn environment_settings_read(
        &self,
        caller: &Caller,
        args: EnvironmentSettingsReadArgs,
    ) -> SurfaceResult {
        let _ = (caller, args);
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "not_supported",
            "environment.settings_read is not supported here",
            false,
        )
    }
    /// `environment.usage`: read aggregated local token & cost usage from the host Usage Ledger.
    async fn environment_usage(
        &self,
        caller: &Caller,
        args: EnvironmentUsageArgs,
    ) -> SurfaceResult {
        let _ = (caller, args);
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "not_supported",
            "environment.usage is not supported here",
            false,
        )
    }
    /// `environment.settings_update`: update allowlisted host settings via `UpdateSettings`.
    async fn environment_settings_update(
        &self,
        caller: &Caller,
        args: EnvironmentSettingsUpdateArgs,
    ) -> SurfaceResult {
        let _ = (caller, args);
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "not_supported",
            "environment.settings_update is not supported here",
            false,
        )
    }
    /// `provider.set_enabled`: enable or disable a provider instance via `SetProviderInstance`.
    async fn provider_set_enabled(
        &self,
        caller: &Caller,
        args: ProviderSetEnabledArgs,
    ) -> SurfaceResult {
        let _ = (caller, args);
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "not_supported",
            "provider.set_enabled is not supported here",
            false,
        )
    }
    /// `provider.update`: update a provider instance's enabled state and/or Code Mode setting.
    async fn provider_update(&self, caller: &Caller, args: ProviderUpdateArgs) -> SurfaceResult {
        let _ = (caller, args);
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "not_supported",
            "provider.update is not supported here",
            false,
        )
    }
    /// Resolve whether `goat_run` (`code.run`) is exposed for `grant` (2-layer probe + freeze).
    async fn resolve_code_mode_exposed(&self, _grant: &McpGrant) -> bool {
        false
    }
    /// Non-`None` when the OS sandbox probe currently gates `goat_run` off (fail-closed).
    fn sandbox_gate_reason(&self) -> Option<String> {
        None
    }
    /// Live check whether the provider instance currently has `codeMode == Off`.
    /// Used on `code.run` execution so switching a provider to `Off` takes effect immediately in
    /// running sessions without mutating the frozen `tools/list` surface.
    fn is_code_mode_disabled_live(&self, _grant: &McpGrant) -> bool {
        false
    }
    /// Latest probed provider CLI/engine version for metadata-only Code Mode telemetry.
    fn provider_version(&self, _grant: &McpGrant) -> Option<String> {
        None
    }
    /// Record Layer 2 MCP `initialize` client capability hint (never used for permissions).
    fn record_mcp_initialize(
        &self,
        _grant: &McpGrant,
        _client_name: Option<&str>,
        _has_native_code_mode: bool,
    ) {
    }
    /// Shared QuickJS cell supervisor for `code.run` (`goat_run`).
    fn screen_supervisor(&self) -> Option<Arc<crate::screen::supervisor::Supervisor>> {
        None
    }
    /// Host-authoritative cell replay journal store.
    fn cell_journals(&self) -> Option<Arc<crate::screen::journal::CellJournalStore>> {
        None
    }
    /// Ephemeral redacted script store referenced by `scriptBlobId`.
    fn ephemeral_scripts(&self) -> Option<Arc<crate::screen::journal::EphemeralScriptStore>> {
        None
    }
    /// Per-turn shared task counter enforcing `CODE_TASKS_PER_TURN_MAX` (8).
    fn turn_code_task_count(&self, _caller: &Caller) -> Arc<std::sync::atomic::AtomicU32> {
        Arc::new(std::sync::atomic::AtomicU32::new(0))
    }
    /// Redact live and pattern-matched secrets from free-form text.
    fn redact_text(&self, text: &str) -> String {
        crate::secrets::redact::redact_text(text)
    }
    /// Persist a strictly source-free `TurnItemBody::ScreenCell` row for a finished code cell.
    async fn record_code_cell_item(
        &self,
        _caller: &Caller,
        _cell_id: &str,
        _status: goat2_contracts::ScreenRunStatus,
        _action: goat2_contracts::ScreenCellActionKind,
        _started_at: String,
        _duration_ms: u64,
    ) {
    }
    /// Fallback hook to attach `CodeCellApprovalMeta` to an opened approval request if not
    /// already embedded at `RequestOpened` time.
    async fn attach_code_cell_approval(
        &self,
        _caller: &Caller,
        _request_id: &str,
        _meta: goat2_contracts::CodeCellApprovalMeta,
    ) {
    }
    /// Receive a redacted and bounded Code Mode notification.
    async fn emit_code_cell_notify(
        &self,
        _caller: &Caller,
        _cell_id: &str,
        _seq: u32,
        _message: &str,
    ) {
    }
    /// Record live inner-call progress for an in-flight `goat_run` cell and rebroadcast any
    /// matching running timeline row.
    async fn update_code_run_progress(
        &self,
        _caller: &Caller,
        _cell_id: &str,
        _title: Option<String>,
        _inner_calls: Vec<goat2_contracts::CodeRunInnerCall>,
        _total: u32,
    ) {
    }
    /// Finalize inner-call progress for a finished `goat_run` cell and store a cell-id-matched
    /// recovery snapshot for engines that strip MCP tool results.
    async fn finish_code_run_progress(
        &self,
        _caller: &Caller,
        _cell_id: &str,
        _title: Option<String>,
        _inner_calls: Vec<goat2_contracts::CodeRunInnerCall>,
        _total: u32,
    ) {
    }
    /// `provider.set_default`: set the default provider/model via `SetProviderInstance` + `UpdateSettings`.
    async fn provider_set_default(
        &self,
        caller: &Caller,
        args: ProviderSetDefaultArgs,
    ) -> SurfaceResult {
        let _ = (caller, args);
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "not_supported",
            "provider.set_default is not supported here",
            false,
        )
    }
    /// provider.use: choose the account new work of a driver uses when it names none.
    async fn provider_use(&self, caller: &Caller, args: ProviderUseArgs) -> SurfaceResult {
        let _ = (caller, args);
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "not_supported",
            "provider.use is not supported here",
            false,
        )
    }
    /// `provider.check`: refresh provider probes and model catalogs via `RefreshProviders`.
    async fn provider_check(&self, caller: &Caller, args: ProviderCheckArgs) -> SurfaceResult {
        let _ = (caller, args);
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "not_supported",
            "provider.check is not supported here",
            false,
        )
    }
    /// `machine.status`: read local and fleet machine status (redacted).
    async fn machine_status(&self, caller: &Caller, args: MachineStatusArgs) -> SurfaceResult {
        let _ = (caller, args);
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "not_supported",
            "machine.status is not supported here",
            false,
        )
    }
    /// `machine.connect`: open a remote machine connection via `OpenMachine` (+ optional `SetMachineInterest`).
    async fn machine_connect(&self, caller: &Caller, args: MachineConnectArgs) -> SurfaceResult {
        let _ = (caller, args);
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "not_supported",
            "machine.connect is not supported here",
            false,
        )
    }
    /// `machine.trust`: trust a changed machine identity via `TrustMachine`.
    async fn machine_trust(&self, caller: &Caller, args: MachineTrustArgs) -> SurfaceResult {
        let _ = (caller, args);
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "not_supported",
            "machine.trust is not supported here",
            false,
        )
    }
    /// `machine.forget`: forget a bound machine via `ForgetMachine`.
    async fn machine_forget(&self, caller: &Caller, args: MachineForgetArgs) -> SurfaceResult {
        let _ = (caller, args);
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "not_supported",
            "machine.forget is not supported here",
            false,
        )
    }
    /// `machine.cordon`: cordon a machine so it refuses new placements while preserving running work.
    async fn machine_cordon(&self, caller: &Caller, args: MachineCordonArgs) -> SurfaceResult {
        let _ = (caller, args);
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "not_supported",
            "machine.cordon is not supported here",
            false,
        )
    }
    /// `machine.uncordon`: uncordon a machine back to active placement admission.
    async fn machine_uncordon(&self, caller: &Caller, args: MachineUncordonArgs) -> SurfaceResult {
        let _ = (caller, args);
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "not_supported",
            "machine.uncordon is not supported here",
            false,
        )
    }
    /// `machine.drain`: transition a machine into draining (or drained if zero runs are active).
    async fn machine_drain(&self, caller: &Caller, args: MachineDrainArgs) -> SurfaceResult {
        let _ = (caller, args);
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "not_supported",
            "machine.drain is not supported here",
            false,
        )
    }
    /// `machine.complete_drain`: finalize draining once zero active runs remain.
    async fn machine_complete_drain(
        &self,
        caller: &Caller,
        args: MachineCompleteDrainArgs,
    ) -> SurfaceResult {
        let _ = (caller, args);
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "not_supported",
            "machine.complete_drain is not supported here",
            false,
        )
    }
    /// `machine.hide`: hide a bound machine from this hub's fleet views (#4438).
    async fn machine_hide(&self, caller: &Caller, args: MachineHideArgs) -> SurfaceResult {
        let _ = (caller, args);
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "not_supported",
            "machine.hide is not supported here",
            false,
        )
    }
    /// `machine.unhide`: show a hidden machine again (#4438).
    async fn machine_unhide(&self, caller: &Caller, args: MachineHideArgs) -> SurfaceResult {
        let _ = (caller, args);
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "not_supported",
            "machine.unhide is not supported here",
            false,
        )
    }
    /// `machine.decommission`: drain, wait, uninstall/wipe, leave, forget and power off a machine (#4437).
    async fn machine_decommission(
        &self,
        caller: &Caller,
        args: MachineDecommissionArgs,
    ) -> SurfaceResult {
        let _ = (caller, args);
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "not_supported",
            "machine.decommission is not supported here",
            false,
        )
    }
    /// `machine.decommission_status`: the decommissions this host keeps (#4437).
    async fn machine_decommission_status(
        &self,
        caller: &Caller,
        args: MachineDecommissionStatusArgs,
    ) -> SurfaceResult {
        let _ = (caller, args);
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "not_supported",
            "machine.decommission_status is not supported here",
            false,
        )
    }
    /// `machine.placement`: rank eligible fleet machines for workload placement.
    async fn machine_placement(
        &self,
        caller: &Caller,
        args: MachinePlacementArgs,
    ) -> SurfaceResult {
        let _ = (caller, args);
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "not_supported",
            "machine.placement is not supported here",
            false,
        )
    }
    async fn memory_search(&self, caller: &Caller, args: MemorySearchArgs) -> SurfaceResult {
        let _ = (caller, args);
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "memory_unavailable",
            "memory.search is not supported here",
            false,
        )
    }
    async fn memory_read(&self, caller: &Caller, args: MemoryReadArgs) -> SurfaceResult {
        let _ = (caller, args);
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "memory_unavailable",
            "memory.read is not supported here",
            false,
        )
    }
    async fn memory_edit(&self, caller: &Caller, args: MemoryEditArgs) -> SurfaceResult {
        let _ = (caller, args);
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "memory_unavailable",
            "memory.edit is not supported here",
            false,
        )
    }
    async fn memory_remember(&self, caller: &Caller, args: MemoryRememberArgs) -> SurfaceResult {
        let _ = (caller, args);
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "memory_unavailable",
            "memory.remember is not supported here",
            false,
        )
    }
    async fn memory_forget(&self, caller: &Caller, args: MemoryForgetArgs) -> SurfaceResult {
        let _ = (caller, args);
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "memory_unavailable",
            "memory.forget is not supported here",
            false,
        )
    }
    async fn memory_source(&self, caller: &Caller, args: MemorySourceArgs) -> SurfaceResult {
        let _ = (caller, args);
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "memory_unavailable",
            "memory.source is not supported here",
            false,
        )
    }
    async fn memory_status(&self, caller: &Caller, args: MemoryStatusArgs) -> SurfaceResult {
        let _ = (caller, args);
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "memory_unavailable",
            "memory.status is not supported here",
            false,
        )
    }
    /// `schedule.create` (`goat_schedule_create`): create a persistent scheduled task.
    async fn schedule_create(
        &self,
        caller: &Caller,
        args: crate::mcp::schedule::ScheduleCreateArgs,
    ) -> SurfaceResult {
        let _ = (caller, args);
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "not_supported",
            "schedule.create is not supported here",
            false,
        )
    }
    /// `schedule.list` (`goat_schedule_list`): list scheduled tasks in scope.
    async fn schedule_list(
        &self,
        caller: &Caller,
        args: crate::mcp::schedule::ScheduleListArgs,
    ) -> SurfaceResult {
        let _ = (caller, args);
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "not_supported",
            "schedule.list is not supported here",
            false,
        )
    }
    /// `schedule.update` (`goat_schedule_update`): update or pause a scheduled task.
    async fn schedule_update(
        &self,
        caller: &Caller,
        args: crate::mcp::schedule::ScheduleUpdateArgs,
    ) -> SurfaceResult {
        let _ = (caller, args);
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "not_supported",
            "schedule.update is not supported here",
            false,
        )
    }
    /// `schedule.delete` (`goat_schedule_delete`): delete a scheduled task.
    async fn schedule_delete(
        &self,
        caller: &Caller,
        args: crate::mcp::schedule::ScheduleDeleteArgs,
    ) -> SurfaceResult {
        let _ = (caller, args);
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "not_supported",
            "schedule.delete is not supported here",
            false,
        )
    }
    /// `schedule.run` (`goat_schedule_run`): dispatch an immediate manual run of a scheduled task.
    async fn schedule_run(
        &self,
        caller: &Caller,
        args: crate::mcp::schedule::ScheduleRunArgs,
    ) -> SurfaceResult {
        let _ = (caller, args);
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "not_supported",
            "schedule.run is not supported here",
            false,
        )
    }
    /// `schedule.delivery_list` (`goat_schedule_delivery_list`): list retained webhook deliveries.
    async fn schedule_delivery_list(
        &self,
        caller: &Caller,
        args: crate::mcp::schedule::ScheduleDeliveryListArgs,
    ) -> SurfaceResult {
        let _ = (caller, args);
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "not_supported",
            "schedule.delivery_list is not supported here",
            false,
        )
    }
    /// `schedule.test_filter` (`goat_schedule_test_filter`): dry-run a webhook task's filters,
    /// semantic classifier and template against a sample payload (B-06).
    async fn schedule_test_filter(
        &self,
        caller: &Caller,
        args: crate::mcp::schedule::ScheduleTestFilterArgs,
    ) -> SurfaceResult {
        let _ = (caller, args);
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "not_supported",
            "schedule.test_filter is not supported here",
            false,
        )
    }
    /// `scheduler.status` (`goat_scheduler_status`): read fleet placement and scheduler status.
    async fn scheduler_status(
        &self,
        caller: &Caller,
        args: crate::mcp::schedule::SchedulerStatusArgs,
    ) -> SurfaceResult {
        let _ = (caller, args);
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "not_supported",
            "scheduler.status is not supported here",
            false,
        )
    }
    /// `decision.request`: request a durable decision with options on this thread.
    async fn decision_request(&self, caller: &Caller, args: DecisionRequestArgs) -> SurfaceResult {
        let _ = (caller, args);
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "not_supported",
            "decision.request is not supported here",
            false,
        )
    }
    /// `task.read`: inspect a delegated child task or launched thread's state and latest output.
    async fn task_read(&self, caller: &Caller, args: TaskReadArgs) -> SurfaceResult {
        let _ = (caller, args);
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "not_supported",
            "task.read is not supported here",
            false,
        )
    }
    /// MCP `tasks/list`: list delegated child tasks and launches owned by the calling thread.
    async fn task_list(&self, caller: &Caller, args: TaskListArgs) -> SurfaceResult {
        let _ = (caller, args);
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "not_supported",
            "task.list is not supported here",
            false,
        )
    }
    /// `task.cancel`: cancel a running delegated child task or launched thread.
    async fn task_cancel(&self, caller: &Caller, args: TaskCancelArgs) -> SurfaceResult {
        let _ = (caller, args);
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "not_supported",
            "task.cancel is not supported here",
            false,
        )
    }
    /// `thread.search`: search thread titles and messages across this host.
    async fn thread_search(&self, caller: &Caller, args: ThreadSearchArgs) -> SurfaceResult {
        let _ = (caller, args);
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "not_supported",
            "thread.search is not supported here",
            false,
        )
    }
    /// `thread.unwatch`: stop completion notifications on a thread.
    async fn thread_unwatch(&self, caller: &Caller, args: ThreadUnwatchArgs) -> SurfaceResult {
        let _ = (caller, args);
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "not_supported",
            "thread.unwatch is not supported here",
            false,
        )
    }
    /// Dispatch extra dynamically registered MCP tool paths handled outside the core trait methods.
    async fn dispatch_extra(
        &self,
        caller: &Caller,
        path: &str,
        args: serde_json::Value,
    ) -> Option<SurfaceResult> {
        let _ = (caller, path, args);
        None
    }
    /// Peer-authorized host-level `repo.map` (`projectId` or absolute `path` outside a thread),
    /// called only after the owning host verified the bound full peer (`RemoteThreads` + `ControlThreads`).
    async fn peer_repo_map(&self, _peer_id: &str, _args: serde_json::Value) -> SurfaceResult {
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "not_supported",
            "peer repo.map is not supported here",
            false,
        )
    }
    /// Calling-machine check for remote `repo.map` targeting another machine's project or
    /// outside-workspace absolute path (called before handshake and rechecked before send).
    async fn authorize_remote_repo_map(
        &self,
        _caller: &Caller,
        _target: &crate::remote_symmetry::RemoteRepoMapTarget,
    ) -> Result<(), SurfaceResult> {
        Ok(())
    }
    /// Recheck live authority before a keyed channel action, including cached receipts.
    async fn authorize_channel_action(
        &self,
        _caller: &Caller,
        _path: &str,
        _args: &serde_json::Value,
    ) -> Result<String, SurfaceResult> {
        Err(SurfaceResult::err(
            ErrorCode::PermissionDenied,
            "channel_action_denied",
            "Channel action unavailable.",
            false,
        ))
    }
    /// Runs one `discord.*` tool for `caller`, after the router checked [McpHost::discord_tool_gate].
    async fn discord_tool(
        &self,
        caller: &Caller,
        path: &str,
        args: serde_json::Value,
    ) -> SurfaceResult {
        let _ = (caller, path, args);
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "discord_not_connected",
            "Discord is not connected on this host.",
            false,
        )
    }
    /// Runs one `telegram.*` tool for `caller`, after the router checked [McpHost::telegram_tool_gate].
    async fn telegram_tool(
        &self,
        caller: &Caller,
        path: &str,
        args: serde_json::Value,
    ) -> SurfaceResult {
        let _ = (caller, path, args);
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "telegram_not_connected",
            "Telegram is not connected on this host.",
            false,
        )
    }
    /// Runs one `slack.*` tool for `caller`, after the router checked [McpHost::slack_tool_gate].
    async fn slack_tool(
        &self,
        caller: &Caller,
        path: &str,
        args: serde_json::Value,
    ) -> SurfaceResult {
        let _ = (caller, path, args);
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "slack_not_connected",
            "Slack is not connected on this host.",
            false,
        )
    }
    /// Pre-key authorization for `device.open` so revoked access cannot replay cached credentials.
    async fn authorize_device_open(&self, _caller: &Caller) -> Result<(), SurfaceResult> {
        Ok(())
    }
    /// Pre-key authorization and precondition check for Part 5 modular MCP paths.
    async fn authorize_part5(
        &self,
        caller: &Caller,
        path: &str,
        args: &serde_json::Value,
    ) -> Result<(), SurfaceError> {
        let _ = (caller, path, args);
        Ok(())
    }
    /// Dispatch Part 5 modular MCP paths (`worktree.status`, `worktree.handoff`,
    /// `project.clone`, `project.delete`, `thread.diff`, `queue.promote_to_steer`).
    async fn dispatch_part5(
        &self,
        caller: &Caller,
        path: &str,
        args: serde_json::Value,
    ) -> Option<SurfaceResult> {
        let _ = (caller, path, args);
        None
    }
    /// `appearance.theme_read` (`goat_appearance_theme_read`): read active appearance theme & policy.
    async fn appearance_theme_read(
        &self,
        caller: &Caller,
        args: AppearanceThemeReadArgs,
    ) -> SurfaceResult {
        let _ = (caller, args);
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "not_supported",
            "appearance.theme_read is not supported here",
            false,
        )
    }
    /// `appearance.theme_set` (`goat_appearance_theme_set`): publish or clear a sanitized environment theme.
    async fn appearance_theme_set(
        &self,
        caller: &Caller,
        args: goat2_contracts::AppearanceThemeSetInput,
    ) -> SurfaceResult {
        let _ = (caller, args);
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "not_supported",
            "appearance.theme_set is not supported here",
            false,
        )
    }
    /// `machine.color_set` (`goat_machine_color_set`): set or clear this host machine's accent color.
    async fn machine_color_set(
        &self,
        caller: &Caller,
        args: goat2_contracts::MachineColorSetInput,
    ) -> SurfaceResult {
        let _ = (caller, args);
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "not_supported",
            "machine.color_set is not supported here",
            false,
        )
    }
    /// Runs one local-control-plane-only `connector.*` tool for `caller` (Phase 1).
    async fn connector_tool(
        &self,
        caller: &Caller,
        path: &str,
        args: serde_json::Value,
    ) -> SurfaceResult {
        let _ = (caller, path, args);
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "connectors_unavailable",
            "Connector service is not available on this host.",
            false,
        )
    }
}
