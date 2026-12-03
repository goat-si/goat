//! The host's internal API: what the MCP and WebSocket modules call, implemented by the core.
//!
//! Keeping this seam narrow lets `mcp/` and `ws/` be built and tested against a test double,
//! and lets the core change without touching the transports.

pub mod commands;
pub mod envelope;

use std::sync::Arc;

use async_trait::async_trait;
use goat2_contracts::{
    Epoch, ItemId, LogLine, ResetReason, RunId, ThreadCard, ThreadId, ThreadKind,
};
use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;

pub use commands::{
    AgentSurfaceErrorCode, BotProfile, Command, CommandError, CommandReply, CommandValue, Reason,
    command_error, is_command,
};
pub use envelope::{
    CellAbortBlockedCall, CellAbortSummary, ErrorCode, Handoff, NextCall, SurfaceError,
    SurfaceResult,
};

use crate::store::ThreadStore;

/// `terminal.list` arguments (v1 `AgentTerminalEmptyInput`, agentTerminal.ts:5).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TerminalListArgs {}

/// `terminal.read` arguments (v1 `AgentTerminalReadInput`, agentTerminal.ts:8).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TerminalReadArgs {
    pub handle: String,
    pub cursor: Option<String>,
    pub max_bytes: Option<u32>,
}

/// `terminal.open` arguments (v1 `withClientRequestId(AgentTerminalEmptyInput)`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TerminalOpenArgs {
    pub client_request_id: String,
}

/// `terminal.write` arguments (v1 `withClientRequestId(AgentTerminalWriteInput)`).
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TerminalWriteArgs {
    pub handle: String,
    pub data: String,
    pub client_request_id: String,
}

impl std::fmt::Debug for TerminalWriteArgs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TerminalWriteArgs")
            .field("handle", &"<handle>")
            .field("data_bytes", &self.data.len())
            .field("client_request_id", &self.client_request_id)
            .finish()
    }
}

/// `terminal.clear` / `terminal.restart` / `terminal.close` arguments
/// (v1 `withClientRequestId(AgentTerminalHandleInput)`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TerminalHandleKeyedArgs {
    pub handle: String,
    pub client_request_id: String,
}

/// Provider capability listing arguments (v1 orchestratorMcpCapabilities.ts:12).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderListArgs {
    pub search: Option<String>,
}

/// v1 providerDiagnosis.ts:105-132: local diagnosis selectors (v1's cwd and host checks are not
/// ported: GOAT 2 has no cloud-provider remote checks or remote diagnosis route yet).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderDiagnoseArgs {
    pub instance_id: Option<String>,
    pub driver: Option<String>,
}

/// Arguments for a fork of the caller's thread or direct child.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ThreadForkArgs {
    pub thread_id: Option<ThreadId>,
    pub source_point: MergeBackSourcePoint,
    pub title: Option<String>,
    pub workspace: Option<ForkWorkspace>,
    pub client_request_id: String,
}

/// Workspace selection supported by the fork command.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ForkWorkspace {
    Current,
    Worktree { include_uncommitted: Option<bool> },
}

/// Arguments for transferring a fork's completed run to its origin.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ThreadMergeBackArgs {
    pub source_thread_id: Option<ThreadId>,
    pub target_thread_id: ThreadId,
    pub source_point: MergeBackSourcePoint,
    pub client_request_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum MergeBackSourcePoint {
    LatestStable,
    Run { run_id: RunId },
    Checkpoint { checkpoint_id: String },
}

/// Branch ref listing for a thread's project workspace.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorktreeListArgs {
    pub thread_id: Option<ThreadId>,
    pub query: Option<goat2_contracts::VcsListRefsQuery>,
    pub cursor: Option<u32>,
    pub limit: Option<u32>,
    pub ref_kind: Option<goat2_contracts::VcsRefKind>,
    pub include_matching_remote_refs: Option<bool>,
}

/// Local worktree inventory arguments.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorktreeInventoryArgs {
    pub repo: Option<String>,
}

fn default_true() -> bool {
    true
}

/// Local worktree removal arguments.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorktreeRemoveArgs {
    pub path: Option<String>,
    pub thread_id: Option<String>,
    pub force: Option<bool>,
    pub delete_branch: Option<bool>,
    pub delete_unsaved_branch: Option<bool>,
    pub client_request_id: String,
}

/// Local cleanup preview arguments.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorktreeCleanupArgs {
    pub repo: Option<String>,
    #[serde(default = "default_true")]
    pub dry_run: bool,
    pub client_request_id: String,
}

/// Agent workspace listing arguments (v1 agentWorkspace.ts:33).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkspaceListArgs {
    pub project_id: Option<goat2_contracts::ProjectId>,
    pub thread_id: Option<ThreadId>,
    pub path: Option<String>,
    pub limit: Option<u32>,
    pub cursor: Option<String>,
}

/// Agent workspace file page arguments (v1 agentWorkspace.ts:14).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkspaceReadArgs {
    pub project_id: Option<goat2_contracts::ProjectId>,
    pub thread_id: Option<ThreadId>,
    pub path: String,
    pub offset: Option<u64>,
    pub max_bytes: Option<u32>,
}

/// Conditional agent workspace write (v1 agentWorkspace.ts:61).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkspaceWriteArgs {
    pub project_id: Option<goat2_contracts::ProjectId>,
    pub thread_id: Option<ThreadId>,
    pub path: String,
    pub contents: String,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub expected_version: Option<String>,
    pub text_format: Option<goat2_contracts::workspace_files::WorkspaceTextFormat>,
    pub client_request_id: String,
}

impl WorkspaceWriteArgs {
    pub fn valid(&self) -> bool {
        self.expected_version.as_ref().is_none_or(|v| {
            v.len() == 71
                && v.starts_with("sha256:")
                && v[7..]
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        })
    }
}

/// Agent workspace search arguments; content search extends the v1 path search.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkspaceSearchArgs {
    pub project_id: Option<goat2_contracts::ProjectId>,
    pub thread_id: Option<ThreadId>,
    pub query: String,
    pub limit: Option<u32>,
    pub kind: Option<String>,
    pub case_sensitive: Option<bool>,
    pub whole_word: Option<bool>,
    pub use_regex: Option<bool>,
}

impl WorkspaceSearchArgs {
    pub fn valid(&self) -> bool {
        !self.query.trim().is_empty()
            && self.query.encode_utf16().count() <= 256
            && self.limit.is_none_or(|n| (1..=100).contains(&n))
            && self
                .kind
                .as_deref()
                .is_none_or(|k| k == "name" || k == "content")
    }
}

// ---------------------------------------------------------------- live updates

/// One whole host_status value.
#[derive(Debug, Clone, PartialEq)]
pub struct HostStatusValue {
    pub pressure: goat2_contracts::HostPressure,
    pub disk: goat2_contracts::HostDiskPressure,
    pub admission: goat2_contracts::HostAdmission,
    /// A desktop adapter is attached to the tab relay (host_status.screenRelayReady, P3-S).
    pub screen_relay_ready: bool,
}

/// A card index change, broadcast to every `subscribe_cards`. `Reset`: the host's card relay fell
/// behind the store across a deletion (no tombstones) and cards were missed; start over from the
/// store, as after a lag, and tell clients with this reason.
#[derive(Debug, Clone)]
pub enum CardUpdate {
    Changed(Arc<ThreadCard>),
    Removed {
        thread_id: ThreadId,
        card_seq: u64,
    },
    Reset(ResetReason),
    BotChanged(Arc<BotProfile>),
    /// The same card version served again with host-derived state changed (`unread` after
    /// `mark_read`, `fenced` when the thread's actor trips its write fence): cardSeq does not
    /// move, so it goes only to subscribers that already have this version (CardsSeen::has); one
    /// that does not gets the state with the card itself.
    Refreshed(Arc<ThreadCard>),
    BotRemoved {
        bot_id: goat2_contracts::BotId,
    },
}

/// A live thread change, broadcast to every `subscribe_thread` of that thread.
#[derive(Debug, Clone)]
pub enum ThreadLive {
    /// A finished log line, already on disk.
    Line(Arc<LogLine>),
    /// Append-only streaming text: `offset` = UTF-16 units already sent for this item.
    Text {
        item_id: ItemId,
        /// The stream this text belongs to ([StreamingItem::stream]).
        stream: u64,
        offset: u64,
        stream_kind: goat2_contracts::ContentStreamKind,
        text: String,
    },
    /// A running item, never written to the thread log.
    ItemStarted(Arc<goat2_contracts::TurnItem>),
    /// The item finished (its `item.completed` line follows or preceded); drop its buffer.
    TextDone { item_id: ItemId },
    /// A live usage snapshot, never stored as a frame.
    Usage {
        usage: Box<goat2_contracts::ThreadTokenUsageSnapshot>,
        updated_at: String,
    },
    /// The thread's log was replaced or removed.
    Reset { epoch: Epoch, reason: ResetReason },
}

/// Text of an item still streaming, sent whole (offset 0) when a subscriber joins.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamingItem {
    pub item_id: ItemId,
    /// The host-unique id of this stream (never reused while the host runs): what
    /// [WsHost::live_streams] answers about.
    pub stream: u64,
    pub stream_kind: goat2_contracts::ContentStreamKind,
    /// UTF-16 units of the stream dropped before `text` (a `command_output` item keeps only its
    /// tail, [goat2_contracts::limits::COMMAND_OUTPUT_TAIL_UTF16]); 0 for every other kind.
    pub base: u64,
    pub text: String,
}

/// One page of the attention feed (C5-22): the lost span right after the asked position, if any,
/// then events after it, oldest first. The store builds both in one step from its recorded lost
/// ranges, so a page carries at most one gap and it comes first (the page stops before the next
/// lost range).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AttentionPage {
    pub gap: Option<goat2_contracts::AttentionGap>,
    pub events: Vec<goat2_contracts::ChannelAttentionEvent>,
}

/// What the WebSocket module needs from the host.
#[async_trait]
pub trait WsHost: Send + Sync + 'static {
    /// Restore and expire origin-owned remote card subscriptions for this Pen session.
    fn reconcile_remote_card_holds(&self, _links: &Arc<crate::pen_links::PenLinks>) {}
    /// The UI bearer token (`GOAT2_HOST_TOKEN` or generated).
    fn ui_token(&self) -> String;
    /// Read-only store access for replay and pages (call body reads in `spawn_blocking`).
    fn store(&self) -> Arc<dyn ThreadStore>;
    /// Current bot profiles.
    fn bots(&self) -> Vec<BotProfile>;
    /// A card as clients see it: the stored card with host-derived state overlaid (`unread`, and
    /// `fenced` from the host's memory). Every card a cards subscription hands out goes through this.
    fn serve_card(&self, card: ThreadCard) -> ThreadCard {
        card
    }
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
    /// Release per-connection UI state (machine interests and opened pins) when a UI socket closes.
    fn disconnect_ui(&self, conn_id: u64) {
        let _ = conn_id;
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
    ) -> Result<tokio::sync::watch::Receiver<Vec<goat2_contracts::Project>>, String> {
        Err("this feed is not available yet".to_owned())
    }
    fn watch_project_clones(
        &self,
    ) -> Option<tokio::sync::watch::Receiver<Vec<goat2_contracts::ProjectCloneSnapshot>>> {
        None
    }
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
    /// Host settings, current value and every change; None = this host serves no settings.
    fn watch_settings(
        &self,
    ) -> Option<tokio::sync::watch::Receiver<goat2_contracts::HostSettings>> {
        None
    }
    /// Client appearance settings (`<dataDir>/settings/client.json`), current value and every
    /// change; None = this host serves no appearance feed.
    fn watch_appearance(
        &self,
    ) -> Option<tokio::sync::watch::Receiver<goat2_contracts::ClientAppearanceSettings>> {
        None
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
    /// event sequence on every new event; None = this host serves no attention feed.
    fn watch_attention(&self) -> Option<tokio::sync::watch::Receiver<u64>> {
        None
    }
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
    /// Wakes whenever [WsHost::host_status] may have changed.
    fn watch_host_status(&self) -> Option<tokio::sync::watch::Receiver<u64>> {
        None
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
    fn watch_usage(
        &self,
    ) -> Option<tokio::sync::watch::Receiver<goat2_contracts::UsageLedgerSnapshot>> {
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
    /// One-shot host diagnostics snapshot (`GET /diagnostics`, `host.diagnostics`); None when unavailable.
    async fn diagnostics_snapshot(
        &self,
        opts: crate::diagnostics::HostDiagnosticsOptions,
    ) -> Option<crate::diagnostics::HostDiagnosticsSnapshot> {
        let _ = opts;
        None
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
    /// The live fleet snapshot (lane C's fleet frame; stage A: this device alone, lane R-E).
    /// None = not known yet (the feed waits); Err = the feed is off on this host, with the reason.
    /// Wakes with [WsHost::watch_host_status].
    fn fleet(&self) -> Option<Result<goat2_contracts::FleetSnapshot, String>> {
        None
    }
    /// Remote cards (R-D): what a `subscribe_cards` with `includeRemote` gets besides the local
    /// cards. None = this host holds no remote cards (that subscription then gets local cards only).
    fn remote_cards(&self) -> Option<Arc<goat2_mesh::remote::RemoteCards>> {
        None
    }
    /// Remote update coordinator; `None` when remote update dispatch is not wired on this host.
    fn remote_update(&self) -> Option<Arc<crate::remote_update::RemoteUpdateCoordinator>> {
        None
    }
    /// Pluggable remote update transport executor (defaults to fail-closed unconfigured).
    fn remote_update_executor(
        &self,
    ) -> Arc<dyn crate::remote_update_dispatch::RemoteUpdateExecutor> {
        Arc::new(crate::remote_update_dispatch::DefaultRemoteUpdateExecutor)
    }
    /// This machine's paired phones (R-D): the subscribe_phones feed. None = this host serves no phones.
    fn phones(&self) -> Option<Arc<crate::phones::Phones>> {
        None
    }
    /// The desktop tab relay screen cells use (P3-S); None = this host takes no relay.
    fn screen_relay(&self) -> Option<Arc<crate::screen::relay::TabRelay>> {
        None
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
    /// Live desktop computer-use preview frames hub (`subscribe_preview_frames`);
    /// `None` when live frame capture is not wired on this host.
    fn preview_frames(&self) -> Option<Arc<crate::cua::live_frames::LiveFramesHub>> {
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
    /// True when this host resolves remote `@thread` composer context records
    /// (`ComposerContextRecord::Thread.machine`) through cross-host peer reads: sent as
    /// `host_status.remoteThreadContext`.
    fn serves_remote_thread_context(&self) -> bool {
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
}

// ---------------------------------------------------------------- MCP

/// What an authenticated MCP bearer token stands for (per-thread token or external client token).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpGrant {
    pub thread_id: ThreadId,
    pub process_generation: u64,
    pub host_generation: u64,
    /// Bound when this process starts; only drivers with trustworthy approval identity may run cells.
    pub screen_capable: bool,
    /// Provider driver slug when known (e.g. `"antigravity"`, `"acpRegistry"`, `"codex"`),
    /// used to apply tighter outbound MCP payload caps for ACP/Antigravity callers and Code Mode
    /// capability probing.
    pub driver_kind: Option<String>,
    /// Provider instance identifier bound to this thread when the token was issued.
    pub provider_instance_id: Option<String>,
    /// Per-provider Code Mode setting (`auto` or `off`, default `auto`).
    pub code_mode_setting: goat2_contracts::ProviderCodeMode,
    /// External MCP client token grant when authenticated outside a GOAT thread (`None` for thread tokens).
    pub client: Option<crate::auth::ClientTokenGrant>,
}

impl McpGrant {
    /// Build an MCP grant for an authenticated external client token outside any GOAT thread.
    pub fn outside_client(client: crate::auth::ClientTokenGrant) -> Self {
        Self {
            thread_id: ThreadId::from(format!("client:{}", client.token_id)),
            process_generation: 0,
            host_generation: 0,
            screen_capable: false,
            driver_kind: None,
            provider_instance_id: None,
            code_mode_setting: goat2_contracts::ProviderCodeMode::Off,
            client: Some(client),
        }
    }
}

/// Ephemeral per-call context of an in-flight call (read or write) inside a `goat_run` code cell
/// propagated strictly via `tokio::task_local!` (`ACTIVE_CODE_CELL_CALL`) so approval gates
/// (`control::gate`, `grants`) can embed `CodeCellApprovalMeta` directly into `RequestOpened` and
/// restrict approval scope to 1-call-only `(lineage_id, step_index, fingerprint)`.
#[derive(Clone)]
pub struct ActiveCodeCellCall {
    pub cell_id: String,
    pub lineage_id: String,
    pub step_index: u32,
    pub path: String,
    pub fingerprint: String,
    pub call_line: Option<u32>,
    pub args_summary: Option<String>,
    pub completed_steps: Vec<goat2_contracts::CodeCellCompletedStep>,
    pub redacted_script: Arc<String>,
}

/// The caller of an MCP tool: the run active in the token's thread at call time.
/// Server-issued; never taken from tool arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Caller {
    pub thread_id: ThreadId,
    pub run_id: RunId,
    pub process_generation: u64,
    pub kind: ThreadKind,
}

/// `thread.start` / `goat_thread_start` input: lane C's [goat2_contracts::ThreadStartMcpInput]
/// (C5-41, v1 task.create). [thread_start_input] and [thread_start_target] build one with every
/// optional field absent, for struct-update syntax.
pub use goat2_contracts::{ThreadStartMcpInput, ThreadStartMcpOptions, ThreadStartMcpTarget};

/// A `thread.start` input with only the task set.
pub fn thread_start_input(task: impl Into<String>) -> ThreadStartMcpInput {
    ThreadStartMcpInput {
        task: task.into(),
        title: None,
        cwd: None,
        model: None,
        target: None,
        runtime_mode: None,
        role: None,
        continue_from: None,
        isolation: None,
        mode: None,
        timeout_ms: None,
        client_request_id: None,
        machine: None,
    }
}

/// A `thread.start` target with every field absent.
pub fn thread_start_target() -> ThreadStartMcpTarget {
    ThreadStartMcpTarget {
        provider_instance_id: None,
        model: None,
        options: None,
    }
}

/// `thread.send`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ThreadSendArgs {
    pub thread_id: ThreadId,
    #[serde(default)]
    pub host: Option<String>,
    #[serde(alias = "message")]
    pub text: String,
    #[serde(default)]
    pub mode: Option<goat2_contracts::InputMode>,
    #[serde(default)]
    pub client_request_id: Option<String>,
}

/// `thread.turn_diff`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ThreadTurnDiffArgs {
    pub thread_id: ThreadId,
    pub from_turn_count: u32,
    pub to_turn_count: u32,
    #[serde(default)]
    pub ignore_whitespace: Option<bool>,
}

/// `thread.read`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ThreadReadArgs {
    pub thread_id: ThreadId,
    #[serde(default)]
    pub host: Option<String>,
    /// Read items with seq below this; omit for the latest.
    #[serde(default, alias = "beforePosition")]
    pub before: Option<u64>,
    #[serde(default)]
    pub limit: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub view: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tail: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after_position: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_limit: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_chars_per_item: Option<u32>,
}

/// `thread.status`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ThreadStatusArgs {
    pub thread_id: ThreadId,
    #[serde(default)]
    pub host: Option<String>,
}

/// How remote/launched reports are delivered back to the origin thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ReportDeliveryMode {
    #[default]
    Wake,
    Inbox,
    None,
}

/// `thread.launch`: launch a top-level thread locally or on a remote Pen 2 peer host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ThreadLaunchArgs {
    pub title: String,
    #[serde(default)]
    pub host: Option<String>,
    #[serde(default)]
    pub project_id: Option<goat2_contracts::ProjectId>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub scratch: Option<bool>,
    #[serde(default)]
    pub generate_title: Option<bool>,
    #[serde(default)]
    pub model_selection: Option<goat2_contracts::ModelSelection>,
    #[serde(default)]
    pub runtime_mode: Option<goat2_contracts::RuntimeMode>,
    #[serde(default)]
    pub workspace_strategy: Option<goat2_contracts::WorkspaceStrategy>,
    #[serde(default)]
    pub message: Option<String>,
    #[serde(default)]
    pub notify_on_completion: Option<bool>,
    #[serde(default)]
    pub report_delivery: Option<ReportDeliveryMode>,
    #[serde(default)]
    pub client_request_id: Option<String>,
}

/// Target for `task.create`, extending `ThreadStartMcpTarget` with an optional Pen 2 `host`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TaskCreateTarget {
    #[serde(default)]
    pub host: Option<String>,
    #[serde(default)]
    pub provider_instance_id: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub options: Option<ThreadStartMcpOptions>,
}

/// `task.create`: delegate a bounded task locally (via `thread.start`) or to a remote Pen 2 host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TaskCreateArgs {
    pub task: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub host: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub target: Option<TaskCreateTarget>,
    #[serde(default)]
    pub runtime_mode: Option<goat2_contracts::RuntimeMode>,
    #[serde(default)]
    pub role: Option<goat2_contracts::ThreadStartMcpRole>,
    #[serde(default)]
    pub continue_from: Option<goat2_contracts::ProjectText>,
    #[serde(default)]
    pub isolation: Option<goat2_contracts::ThreadStartMcpIsolation>,
    #[serde(default)]
    pub mode: Option<goat2_contracts::StartMode>,
    #[serde(default)]
    pub timeout_ms: Option<u64>,
    #[serde(default)]
    pub client_request_id: Option<String>,
    #[serde(default)]
    pub machine: Option<goat2_contracts::MachineRef>,
}

/// Status kind for `origin.report` (v1 `RemoteReportKind`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OriginReportStatus {
    Progress,
    Completed,
    Failed,
    NeedsInput,
}

impl OriginReportStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Progress => "progress",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::NeedsInput => "needs_input",
        }
    }
}

/// `origin.report`: send progress, completion, failure, or input request back to this thread's origin.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OriginReportArgs {
    pub status: OriginReportStatus,
    pub summary: String,
    #[serde(default)]
    pub client_request_id: Option<String>,
}

/// Detail level for MCP list/search responses (`"summary"` compact default, `"full"` full records).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ListDetail {
    #[default]
    Summary,
    Full,
}

impl ListDetail {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Summary => "summary",
            Self::Full => "full",
        }
    }
}

/// `thread.list`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ThreadListArgs {
    #[serde(default)]
    pub include_finished: Option<bool>,
    #[serde(default)]
    pub limit: Option<u32>,
    #[serde(default)]
    pub cursor: Option<String>,
    #[serde(default)]
    pub project_id: Option<goat2_contracts::ProjectId>,
    #[serde(default)]
    pub all_projects: Option<bool>,
    #[serde(default)]
    pub all_hosts: Option<bool>,
    #[serde(default)]
    pub host: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub statuses: Option<Vec<String>>,
    #[serde(default)]
    pub title_contains: Option<String>,
    #[serde(default)]
    pub settled: Option<bool>,
    #[serde(default)]
    pub snoozed: Option<bool>,
    #[serde(default)]
    pub include_subagents: Option<bool>,
    #[serde(default)]
    pub detail: Option<ListDetail>,
}

/// `thread.wait`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ThreadWaitArgs {
    pub thread_id: ThreadId,
    /// At most 60 000.
    #[serde(default)]
    pub timeout_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<RunId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until_delegated_work_settled: Option<bool>,
}

/// [crate::core::Host::interrupt_thread]: interrupt one run of a thread (stop_agents; P5-M's
/// v1 `thread.interrupt`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InterruptArgs {
    pub thread_id: ThreadId,
    /// Only this run; another active run, or none, answers already_finished and does nothing.
    /// Absent: the active run, or nothing_to_interrupt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<RunId>,
    /// Recorded on the run's run.finished when it ends interrupted; nothing when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Who stopped it, recorded as run.finished stoppedBy when the run ends interrupted
    /// (stop_agents: the person; P5-M's agent-initiated thread.interrupt: none).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stopped_by: Option<goat2_contracts::StoppedBy>,
    /// The full Stop (hold plus stopping wait-mode children): not built yet, refused.
    #[serde(default)]
    pub stop_cascade: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_request_id: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InterruptStatus {
    Interrupted,
    AlreadyFinished,
    NothingToInterrupt,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InterruptOutcome {
    pub status: InterruptStatus,
    /// interrupted: the run interrupted. already_finished: the thread's active run now (a
    /// replacement), if any; it was left alone. nothing_to_interrupt: none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<RunId>,
    pub stop_cascade: bool,
    /// Wait-mode children stopped with it: none (an interrupt never cascades; their waits end
    /// with the run and they keep running).
    pub children_stopped: Vec<ThreadId>,
}

/// MCP interrupt input, restricted to the caller's child. `run_id` is required (v1: optional):
/// a retry of the same request must never interrupt a later run, and the router's keyed
/// receipt expires 24 h after completion, so the run itself is the durable binding: a retry
/// after that answers already_finished (final approval review P1).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ThreadInterruptArgs {
    pub thread_id: ThreadId,
    pub run_id: RunId,
    pub reason: Option<String>,
    #[serde(default)]
    pub stop_cascade: bool,
    pub client_request_id: String,
}

/// `thread.stop`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ThreadStopArgs {
    pub thread_id: ThreadId,
}

/// `thread.report_result` (worker threads; becomes the parent's `child.reported`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReportResultArgs {
    pub outcome: ReportOutcome,
    pub summary: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commits: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pull_requests: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tests: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<RunId>,
}

/// `decision.request` / `goat_decision_request`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DecisionRequestArgs {
    pub title: String,
    pub context: String,
    pub options: Vec<DecisionOption>,
    #[serde(default)]
    pub recommended: Option<String>,
    #[serde(default)]
    pub required_profile: Option<String>,
    #[serde(default)]
    pub expires_at: Option<String>,
    #[serde(default)]
    pub client_request_id: Option<String>,
}

/// `task.read` / `goat_task_read`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TaskReadArgs {
    pub task_id: ThreadId,
    #[serde(default)]
    pub host: Option<String>,
}

/// `task.cancel` / `goat_task_cancel`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TaskCancelArgs {
    pub task_id: ThreadId,
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    pub client_request_id: Option<String>,
}

/// `thread.search` / `goat_thread_search`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ThreadSearchArgs {
    pub query: String,
    #[serde(default)]
    pub project_id: Option<goat2_contracts::ProjectId>,
    #[serde(default)]
    pub all_projects: Option<bool>,
    #[serde(default)]
    pub limit: Option<u32>,
    #[serde(default)]
    pub cursor: Option<String>,
    #[serde(default)]
    pub detail: Option<ListDetail>,
}

/// `thread.unwatch` / `goat_thread_unwatch`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ThreadUnwatchArgs {
    pub thread_id: ThreadId,
    #[serde(default)]
    pub host: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReportOutcome {
    Succeeded,
    Failed,
    Blocked,
    Cancelled,
}

/// `user.send` / `goat_send_to_user`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UserSendArgs {
    pub kind: goat2_contracts::NotifyKind,
    pub text: String,
}

/// `queued_run.start` (v1 lifecycle.ts @916b5ccc1b2; P5-M owns its catalog entry): start one
/// queued input of a stopped child thread now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QueuedRunStartArgs {
    pub thread_id: ThreadId,
    /// The queued input's id, as queue.list names it.
    pub queued_run_id: goat2_contracts::InputId,
    /// The MCP key: a retry with the same key and arguments replays the first outcome.
    #[serde(default)]
    pub client_request_id: Option<String>,
}

/// `request.ask` / `goat_ask`: a question, an approval, or a decision with options.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RequestAskArgs {
    pub kind: AskKind,
    /// Shown in the inbox, at most 200 characters (longer text is cut).
    pub summary: String,
    #[serde(default)]
    pub detail: Option<String>,
    /// Required for `decision`: the choices a person picks from.
    #[serde(default)]
    pub options: Vec<DecisionOption>,
    /// `decision`: the option id the agent recommends. Silence never approves it.
    #[serde(default)]
    pub recommended: Option<String>,
    /// `question` with choices: 1 to 4 questions shown on one card in turn, each with 2 to 4
    /// options (v1 `OrchestrationV2UserInputQuestion`; limits of Claude's AskUserQuestion,
    /// which v1 maps to the same item).
    #[serde(default)]
    pub questions: Vec<goat2_contracts::UserInputQuestion>,
    /// RFC 3339 time when the request closes unanswered (v1 decision.request expiresAt). Expiry
    /// never approves: the asker is told it expired, which v1 reads as no.
    #[serde(default)]
    pub expires_at: Option<String>,
    #[serde(default)]
    pub client_request_id: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HtmlListArgs {
    #[serde(default)]
    pub cursor: Option<String>,
    #[serde(default)]
    pub limit: Option<usize>,
}

/// `html.render` / `html_render` (v1 apps/server/src/mcp/toolkits/html/tools.ts:66-99 @916b5ccc1b2):
/// exactly one of `html` and `path` (checked by the host, as v1's handler does).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HtmlRenderArgs {
    /// An absolute .html file, at most 4096 UTF-16 units; only a full-access thread may pass one.
    #[serde(default)]
    pub path: Option<String>,
    /// Inline HTML, 1 to 512000 UTF-16 units.
    #[serde(default)]
    pub html: Option<String>,
    /// 1 to 200 UTF-16 units; trimmed when kept ("HTML" when only spaces).
    pub title: String,
    /// An integer; clamped to 80-2000 when kept.
    pub height: f64,
    #[serde(default)]
    pub client_request_id: Option<String>,
}

impl HtmlRenderArgs {
    /// v1's Schema checks (tools.ts:18-20, 72-82): lengths in UTF-16 units, height an integer.
    pub fn check(&self) -> Result<(), String> {
        let units = |s: &str| s.encode_utf16().count();
        if let Some(html) = &self.html
            && !(1..=crate::html_render::MAX_HTML_LENGTH).contains(&units(html))
        {
            return Err("html must be 1 to 512000 characters".into());
        }
        if let Some(path) = &self.path
            && units(path) > crate::html_render::MAX_PATH_LENGTH
        {
            return Err("path must be at most 4096 characters".into());
        }
        if !(1..=crate::html_render::MAX_TITLE_LENGTH).contains(&units(&self.title)) {
            return Err("title must be 1 to 200 characters".into());
        }
        if !self.height.is_finite()
            || self.height.fract() != 0.0
            || self.height.abs() > 9_007_199_254_740_991.0
        {
            return Err("height must be an integer".into());
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AskKind {
    Question,
    Approval,
    Decision,
}

pub use goat2_contracts::DecisionOption;

/// \`bot.notes_read\` / \`goat_bot_notes_read\`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BotNotesReadArgs {
    /// Words to match older notes against (the newest notes always show).
    #[serde(default)]
    pub query: Option<String>,
}

/// \`bot.notes_change\` / \`goat_bot_notes_change\`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BotNotesChangeArgs {
    /// The note, one line, at most 500 characters (longer is cut).
    pub note: String,
    /// The text of the earlier note this one replaces.
    #[serde(default)]
    pub replaces: Option<String>,
    #[serde(default)]
    pub client_request_id: Option<String>,
}

/// `handoff.withdraw` / `goat_handoff_withdraw` (v1 `HandoffWithdrawInput`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HandoffWithdrawArgs {
    pub handoff_id: String,
}

/// Durable state of a request behind an operation's human handoff.
#[derive(Debug, Clone, PartialEq)]
pub enum HandoffObservation {
    Pending,
    Cancelled,
    Unknown,
    /// A domain may provide a separately persisted execution result.
    Result(Box<SurfaceResult>),
}

/// Project create input with the required MCP retry key.
/// `project.list` MCP arguments: `goat2_contracts::ProjectListInput` plus optional `detail`.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectListArgs {
    #[serde(flatten)]
    pub input: goat2_contracts::ProjectListInput,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<ListDetail>,
}

impl From<goat2_contracts::ProjectListInput> for ProjectListArgs {
    fn from(input: goat2_contracts::ProjectListInput) -> Self {
        Self {
            input,
            detail: None,
        }
    }
}

impl<'de> serde::Deserialize<'de> for ProjectListArgs {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde::de::Error;
        let mut value = serde_json::Value::deserialize(deserializer)?;
        let fields = value
            .as_object_mut()
            .ok_or_else(|| D::Error::custom("expected an object"))?;
        let detail = match fields.remove("detail") {
            Some(serde_json::Value::Null) => {
                return Err(D::Error::custom("detail must be \"summary\" or \"full\""));
            }
            Some(raw) => Some(serde_json::from_value(raw).map_err(D::Error::custom)?),
            None => None,
        };
        let input = serde_json::from_value(value).map_err(D::Error::custom)?;
        Ok(Self { input, detail })
    }
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectCreateArgs {
    #[serde(flatten)]
    pub input: goat2_contracts::ProjectCreateInput,
    pub client_request_id: String,
}

impl<'de> serde::Deserialize<'de> for ProjectCreateArgs {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde::de::Error;
        let mut value = serde_json::Value::deserialize(deserializer)?;
        let fields = value
            .as_object_mut()
            .ok_or_else(|| D::Error::custom("expected an object"))?;
        let key = fields
            .remove("clientRequestId")
            .ok_or_else(|| D::Error::missing_field("clientRequestId"))?;
        let client_request_id = serde_json::from_value(key).map_err(D::Error::custom)?;
        let input = serde_json::from_value(value).map_err(D::Error::custom)?;
        Ok(Self {
            input,
            client_request_id,
        })
    }
}

/// Project update input with the required MCP retry key.
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectUpdateArgs {
    #[serde(flatten)]
    pub input: goat2_contracts::ProjectUpdateInput,
    pub client_request_id: String,
}

impl<'de> serde::Deserialize<'de> for ProjectUpdateArgs {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde::de::Error;
        let mut value = serde_json::Value::deserialize(deserializer)?;
        let fields = value
            .as_object_mut()
            .ok_or_else(|| D::Error::custom("expected an object"))?;
        let key = fields
            .remove("clientRequestId")
            .ok_or_else(|| D::Error::missing_field("clientRequestId"))?;
        let client_request_id = serde_json::from_value(key).map_err(D::Error::custom)?;
        let input = serde_json::from_value(value).map_err(D::Error::custom)?;
        Ok(Self {
            input,
            client_request_id,
        })
    }
}

/// `attachment.prepare_upload` (v1 tools.ts:41-46 @916b5ccc1b2: `{upload, clientRequestId}`). The
/// upload is always the calling thread's: v1 has no target and neither does GOAT 2.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AttachmentPrepareUploadArgs {
    pub upload: goat2_contracts::AttachmentUploadRequest,
    pub client_request_id: String,
}

/// `attachment.pending_list` (v1 `Tool.EmptyParams`, tools.ts:47-50).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AttachmentPendingListArgs {}

/// `attachment.discard` (v1 `AttachmentDeleteInput`, assets.ts:148-150).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AttachmentDiscardArgs {
    pub attachment_id: String,
}

/// One attachment of `thread.send_attachments` (v1 `McpAttachmentInput`, toolkits/attachment/
/// input.ts: a chat image or file attachment without screenshot provenance). `blob` may be left
/// out, as in send_input; the host sends its own record of the upload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct McpAttachmentInput {
    #[serde(rename = "type")]
    pub kind: goat2_contracts::ChatAttachmentTypeKnown,
    pub id: String,
    pub name: String,
    pub mime_type: String,
    pub size_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blob: Option<goat2_contracts::BlobRef>,
}

impl From<McpAttachmentInput> for goat2_contracts::ChatAttachment {
    fn from(v: McpAttachmentInput) -> Self {
        Self {
            kind: v.kind.into(),
            id: v.id,
            name: v.name,
            mime_type: v.mime_type,
            size_bytes: v.size_bytes,
            blob: v.blob,
        }
    }
}

/// Placement constraints for `host.status`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HostStatusPlacementArgs {
    #[serde(default)]
    pub provider_instance_id: Option<String>,
    #[serde(default)]
    pub driver: Option<String>,
    #[serde(default)]
    pub platform: Option<String>,
}

/// `host.status` (`goat_host_status`) arguments.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HostStatusArgs {
    #[serde(default)]
    pub host: Option<String>,
    #[serde(default)]
    pub local: Option<bool>,
    #[serde(default)]
    pub placement: Option<HostStatusPlacementArgs>,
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
}

/// `thread.send_attachments` (v1 tools.ts:73-93). `threadId` absent or the caller's own thread;
/// any other thread answers not_available (lane E: moving an upload between threads would take two
/// thread locks).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ThreadSendAttachmentsArgs {
    #[serde(default)]
    pub thread_id: Option<ThreadId>,
    #[serde(default)]
    pub message: Option<String>,
    pub attachments: Vec<McpAttachmentInput>,
    pub client_request_id: String,
}

/// `environment.settings_read` (`goat_environment_settings_read`) arguments.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EnvironmentSettingsReadArgs {
    #[serde(default)]
    pub keys: Option<Vec<String>>,
}

/// `environment.usage` (`goat_environment_usage`) arguments.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EnvironmentUsageArgs {
    #[serde(default)]
    pub window: Option<goat2_contracts::UsageLedgerWindow>,
    #[serde(default)]
    pub refresh: Option<bool>,
    #[serde(default)]
    pub host: Option<String>,
    #[serde(default)]
    pub fleet: Option<bool>,
}

/// `environment.settings_update` (`goat_environment_settings_update`) arguments.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EnvironmentSettingsUpdateArgs {
    pub patch: serde_json::Map<String, serde_json::Value>,
    pub client_request_id: String,
}

/// `provider.set_enabled` (`goat_provider_set_enabled`) arguments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderSetEnabledArgs {
    pub instance_id: String,
    pub enabled: bool,
    pub client_request_id: String,
}

/// `provider.update` (`goat_provider_update`) arguments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderUpdateArgs {
    pub instance_id: String,
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub code_mode: Option<goat2_contracts::ProviderCodeMode>,
    pub client_request_id: String,
}

/// `provider.set_default` (`goat_provider_set_default`) arguments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderSetDefaultArgs {
    pub instance_id: String,
    #[serde(default)]
    pub model: Option<String>,
    pub client_request_id: String,
}

/// `provider.check` (`goat_provider_check`) arguments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderCheckArgs {
    #[serde(default)]
    pub instance_id: Option<String>,
    #[serde(default)]
    pub refresh_models: Option<bool>,
    pub client_request_id: String,
}

/// `machine.status` (`goat_machine_status`) arguments.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MachineStatusArgs {
    #[serde(default)]
    pub node_id: Option<String>,
}

/// `machine.connect` (`goat_machine_connect`) arguments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MachineConnectArgs {
    pub node_id: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub interest: Option<String>,
    pub client_request_id: String,
}

/// `machine.trust` (`goat_machine_trust`) arguments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MachineTrustArgs {
    pub pen_node_id: String,
    pub device_id: String,
    pub client_request_id: String,
}

/// `machine.forget` (`goat_machine_forget`) arguments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MachineForgetArgs {
    pub node_id: String,
    pub client_request_id: String,
}

/// `machine.cordon` (`goat_machine_cordon`) arguments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MachineCordonArgs {
    pub node_id: String,
    pub client_request_id: String,
}

/// `machine.uncordon` (`goat_machine_uncordon`) arguments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MachineUncordonArgs {
    pub node_id: String,
    pub client_request_id: String,
}

/// `machine.drain` (`goat_machine_drain`) arguments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MachineDrainArgs {
    pub node_id: String,
    pub client_request_id: String,
}

/// `machine.complete_drain` (`goat_machine_complete_drain`) arguments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MachineCompleteDrainArgs {
    pub node_id: String,
    pub client_request_id: String,
}

/// `machine.placement` (`goat_machine_placement`) arguments.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MachinePlacementArgs {
    #[serde(default)]
    pub platform: Option<String>,
    #[serde(default)]
    pub provider_instance_id: Option<String>,
    #[serde(default)]
    pub driver: Option<String>,
    #[serde(default)]
    pub min_disk_bytes: Option<u64>,
    #[serde(default)]
    pub prefer_direct: Option<bool>,
}

/// What the MCP module needs from the host. The MCP module owns the registry, `goat_describe`,
/// argument decoding, `clientRequestId` reservation and the HTTP/auth layer; the host owns the
/// effects. Every method returns the v1 three-shape envelope.
#[async_trait]
pub trait McpHost: Send + Sync + 'static {
    /// Resolve a bearer token. `None` = unknown or revoked token (HTTP 401).
    fn grant(&self, token: &str) -> Option<McpGrant>;
    /// Where keyed call outcomes are kept across restarts (`<dataDir>/mcp-keys/mcp-keys.sqlite`); None
    /// keeps them in memory for this start only.
    fn data_dir(&self) -> Option<std::path::PathBuf> {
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
    async fn provider_addable_list(&self, _caller: &Caller) -> SurfaceResult {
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
    async fn thread_list(&self, caller: &Caller, args: ThreadListArgs) -> SurfaceResult;
    async fn thread_wait(&self, caller: &Caller, args: ThreadWaitArgs) -> SurfaceResult;
    async fn thread_stop(&self, caller: &Caller, args: ThreadStopArgs) -> SurfaceResult;
    async fn authorize_thread_interrupt(
        &self,
        caller: &Caller,
        args: &ThreadInterruptArgs,
    ) -> Result<(), SurfaceError>;
    async fn thread_interrupt(&self, caller: &Caller, args: ThreadInterruptArgs) -> SurfaceResult;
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
    /// Read-only: the target is the calling thread (absent or equal); anything else answers
    /// not_available.
    async fn authorize_thread_send_attachments(
        &self,
        caller: &Caller,
        args: &ThreadSendAttachmentsArgs,
    ) -> Result<(), SurfaceError>;
    /// `thread.send_attachments`: the person's send_input path with the caller's run checked by
    /// the thread's actor at admission.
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
    /// `clientRequestId`.
    #[allow(clippy::result_large_err)]
    async fn authorize_schedule_write(
        &self,
        caller: &Caller,
        path: &str,
        target_task_id: Option<&str>,
        mutates_execution: bool,
    ) -> Result<(), SurfaceResult> {
        let _ = (caller, path, target_task_id, mutates_execution);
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
}

/// `appearance.theme_read` arguments.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AppearanceThemeReadArgs {}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MemorySearchArgs {
    pub query: String,
    #[serde(default)]
    pub scope: Option<goat2_contracts::MemoryScope>,
    #[serde(default)]
    pub project_key: Option<String>,
    #[serde(default)]
    pub thread_id: Option<String>,
    #[serde(default)]
    pub limit: Option<u32>,
    #[serde(skip)]
    pub scope_environment_id: Option<String>,
}

mod memory_search;

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MemoryReadArgs {
    pub path: String,
    #[serde(default)]
    pub include_history: Option<bool>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MemoryEditArgs {
    pub path: String,
    pub content: String,
    #[serde(default)]
    pub base_revision: Option<String>,
    #[serde(default)]
    pub allow_shrink: Option<bool>,
    #[serde(default)]
    pub source_id: Option<String>,
    #[serde(default)]
    pub client_request_id: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MemoryRememberArgs {
    pub scope: goat2_contracts::MemoryScope,
    pub text: String,
    #[serde(default)]
    pub memory_id: Option<String>,
    #[serde(default)]
    pub project_key: Option<String>,
    #[serde(default)]
    pub source_id: Option<String>,
    #[serde(default)]
    pub provenance: Option<String>,
    #[serde(default)]
    pub client_request_id: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MemoryForgetArgs {
    #[serde(default)]
    pub memory_id: Option<String>,
    #[serde(default)]
    pub sentence: Option<String>,
    #[serde(default)]
    pub source_id: Option<String>,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub client_request_id: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MemorySourceArgs {
    pub path: String,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MemoryStatusArgs {}
