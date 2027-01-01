//! What the WebSocket module needs from the host ([`WsHost`]).

use std::any::Any;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Arc, atomic::AtomicBool};
use std::time::Instant;

use async_trait::async_trait;
use goat2_contracts::storage_cleanup::StorageCleanupReport;
use goat2_contracts::*;
use goat2_host_assets::assets::AssetService;
use serde_json::Value;
use tokio::sync::{broadcast, mpsc, watch, watch::Receiver as WatchRx};

use super::types::{not_available, not_available_boxed, *};
use super::ws_host_vault::{BoxCmdRes, OptArc, OptWatch, sealed_unavailable, vault_unavailable};
use super::*;
use crate::diagnostics::{
    HostDiagnosticsOptions, HostDiagnosticsSnapshot, ProblemReportBundle, ProblemReportRequest,
};
use crate::mcp::remote_dispatch::{PeerRpcRequest, PeerRpcResponse};
use crate::pen_links::PenLinks;
use crate::providers::ProviderList;
use crate::store::ThreadStore;
use crate::ws::peer::{Peer, PeerAccess};

/// What the WebSocket module needs from the host.
#[async_trait]
pub trait WsHost: Send + Sync + 'static {
    /// Whether a thread here holds Google Workspace data that may not leave this machine.
    fn keeps_chat_text_here(&self, _thread: &ThreadId) -> bool {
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
    fn asset_service(&self) -> OptArc<AssetService> {
        None
    }
    /// Workspace root and runtime mode for `thread_id`, used by media-gen save-path checks.
    async fn thread_media_context(&self, _thread_id: &ThreadId) -> Option<MediaCallerContext> {
        None
    }
    /// The address of this host's own MCP server.
    fn mcp_url(&self) -> Option<String> {
        None
    }
    /// The keys programs outside GOAT sign in with.
    fn client_tokens(&self) -> Option<&crate::auth::ClientTokenStore> {
        None
    }
    /// Host-owned root for local storage measurement.
    fn storage_measure_dir(&self) -> Option<PathBuf> {
        None
    }
    /// Removes the debug output build tools made in this host's idle worktrees, or says what would go.
    async fn clean_build_outputs(
        &self,
        _dry_run: bool,
    ) -> Result<BuildOutputCleanup, CommandError> {
        Err(not_available("this host has no worktrees"))
    }
    /// B-08: the data directory whose `bot-api.json` holds this host's bot API keys; None = this
    /// host serves no `bot_api` frames.
    fn bot_api_data_dir(&self) -> Option<PathBuf> {
        None
    }
    /// Data directory under which owner-only remote invocation audit logs are written
    /// (`<data_dir>/audit/remote-calls.jsonl`); None disables audit writing on synthetic test hosts.
    fn audit_data_dir(&self) -> Option<PathBuf> {
        None
    }
    /// Whether this host serves `codex_hooks` (`list` and `update`) for Codex hook approval.
    fn codex_hooks_served(&self) -> bool {
        false
    }
    /// Serve a `codex_hooks` UI request (`list` or `update`). Returns `None` when not served.
    async fn codex_hooks(
        &self,
        _request: CodexHooksRequest,
    ) -> Option<Result<CodexHooksResult, CommandError>> {
        None
    }
    /// Restore and expire origin-owned remote card subscriptions for this Pen session.
    fn reconcile_remote_card_holds(&self, _links: &Arc<PenLinks>) {}
    /// The UI bearer token (`GOAT2_HOST_TOKEN` or generated).
    fn ui_token(&self) -> String;
    /// Read-only store access for replay and pages (call body reads in `spawn_blocking`).
    fn store(&self) -> Arc<dyn ThreadStore>;
    /// Current bot profiles.
    fn bots(&self) -> Vec<BotProfile>;
    /// Recheck the installed roster at delivery, including events queued before a Hub change.
    /// Hosts without an automatic roster keep their ordinary local feed.
    fn bot_event_visible(&self, _id: &BotId) -> bool {
        true
    }
    /// The bot's work rows (S5, `bot_work_changed`): sent with every cards answer too, so a
    /// subscription that lagged or reset gets the rows it may have missed. Empty by default.
    /// The main bot's last proactive status, from memory (never a database read): None while
    /// proactive never ran on this host.
    fn proactive_status(&self) -> OptArc<ProactiveStatusSnapshot> {
        None
    }
    fn bot_work_rows(&self, _bot_id: &BotId) -> Vec<BotWorkRow> {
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
    fn thread_child_machines(&self, _thread_id: &ThreadId, _devices: &[String]) -> Vec<Value> {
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
    fn live_streams(&self, thread_id: &ThreadId, streams: &[u64]) -> HashSet<u64>;
    /// Running items captured after replay under the host's publication fence.
    fn running_items(&self, thread_id: &ThreadId) -> Vec<Arc<TurnItem>>;
    /// Whether a queued start still names the currently running item.
    fn item_is_running(&self, thread_id: &ThreadId, item: &Arc<TurnItem>) -> bool;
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
        conn: u64,
        alive: Arc<AtomicBool>,
        cmd: Command,
    ) -> CommandReply {
        let _ = (conn, alive);
        self.command(cmd).await
    }
    /// The sealed secret commands, and the Vault commands of the local window, with the sender that the connection
    /// authenticated. The other command entries refuse them, because they do not know it.
    async fn sealed_secret_command(
        &self,
        _sender: SealedSender,
        _command: Command,
    ) -> CommandReply {
        sealed_unavailable()
    }
    /// A Vault command of one of the person's own devices ([ClientFrame::is_vault]). Those of the local window
    /// ([ClientFrame::is_local_window_vault]) go to [Self::sealed_secret_command].
    async fn vault_command(&self, _sender: SealedSender, _command: Command) -> CommandReply {
        vault_unavailable()
    }
    /// Whether this host makes offers for sealed answers (HostFrame::HostStatus.secretIntake).
    fn takes_sealed_answers(&self) -> bool {
        false
    }
    /// Phone commands carry a trusted transport identity, never a client-supplied flag.
    /// Hosts that do not implement phone workspace authorization fail closed for rebinds.
    async fn command_from_phone_connection(
        &self,
        conn: u64,
        alive: Arc<AtomicBool>,
        cmd: Command,
    ) -> CommandReply {
        if matches!(cmd, Command::ChangeThreadWorkspace { .. }) {
            return Err(not_available("Phone workspace changes are unavailable."));
        }
        self.command_from_connection(conn, alive, cmd).await
    }
    /// Release per-connection UI state (machine interests and opened pins) when a UI socket closes.
    fn disconnect_ui(&self, _conn_id: u64) {}
    /// Acquire a bounded keep-awake activity lease for an active remote web/mobile client session.
    fn acquire_remote_keep_awake_lease(&self) -> Option<goat2_host_kit::keep_awake::ActivityLease> {
        None
    }
    /// Record a fire-and-forget client surface presence heartbeat for `conn_id`.
    /// When `is_phone` is true, the host forces `ClientSurfaceKind::Mobile`.
    fn update_presence(
        &self,
        _conn_id: u64,
        _is_phone: bool,
        _update: goat2_host_kit::presence_registry::PresenceUpdate,
    ) {
    }
    /// `notification_dismissed` frames (N-2) for connections that registered client presence;
    /// None = this host sends none.
    fn notification_dismissals(&self) -> Option<DismissReceiver> {
        None
    }
    /// The `providers` list: the current value (`None` until the first probes finished) and
    /// every change.
    fn watch_providers(&self) -> WatchRx<ProviderList> {
        watch::channel(None).1
    }
    /// Whether this host delivers G16 provider handoffs (`HostFrame::Providers.providerHandoff`).
    fn provider_handoff(&self) -> bool {
        false
    }
    /// The thread search index (`search_threads`, P5-S); None = this host serves no search.
    fn search_index(&self) -> OptArc<crate::search::SearchIndex> {
        None
    }
    /// Optional peer search client for multi-machine fan-out in `search_threads`.
    fn peer_search_client(&self) -> OptArc<dyn crate::search::federated::PeerSearchClient> {
        self.search_index()
            .and_then(|index| index.peer_search_client())
    }
    /// The `projects` list (live projects, stored order): the current value and every change, or why
    /// this host serves no projects.
    fn watch_projects(&self) -> Result<WatchRx<Vec<Project>>, String>;
    fn watch_project_clones(&self) -> WatchRx<Vec<ProjectCloneSnapshot>>;
    fn start_project_clone(
        &self,
        _req: crate::projects::StartProjectCloneRequest,
    ) -> BoxCmdRes<ProjectCloneStarted> {
        Err(not_available_boxed("Project cloning is unavailable."))
    }
    async fn cancel_project_clone(&self, _id: &str) -> Option<ProjectCloneActionResult> {
        None
    }
    /// Host settings, current value and every change.
    fn watch_settings(&self) -> WatchRx<HostSettings>;
    /// What of this host's settings file was not read (#5720), sent on every `settings` frame; fixed until the host
    /// starts again. None = the file read whole.
    fn settings_read_issue(&self) -> Option<HostSettingsReadIssue> {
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
    fn watch_appearance(&self) -> OptWatch<ClientAppearanceSettings> {
        None
    }
    /// The store behind `watch_appearance`, for the theme routes; None = this host serves none.
    fn appearance_store(&self) -> OptArc<goat2_host_assets::appearance::AppearanceStore> {
        None
    }
    /// Save the person's Settings > Appearance change (`update_appearance`: theme mode, active
    /// palette, imported themes): the settings now saved, or why nothing was written. A saved change
    /// reaches every `watch_appearance` receiver. Hosts that serve `watch_appearance` serve this.
    fn update_appearance(
        &self,
        _patch: ClientAppearancePatch,
    ) -> BoxCmdRes<ClientAppearanceSettings> {
        Err(not_available_boxed(
            "appearance settings are not kept by this host",
        ))
    }
    fn read_client_preferences(&self) -> BoxCmdRes<ClientPreferences> {
        Err(not_available_boxed("client settings unavailable"))
    }
    fn update_client_preferences(
        &self,
        _patch: ClientPreferencesPatch,
    ) -> BoxCmdRes<ClientPreferences> {
        Err(not_available_boxed("client settings unavailable"))
    }
    fn main_bot_model_chosen_by_person(&self) -> Option<bool> {
        None
    }
    /// This machine's custom keyboard shortcuts (`<dataDir>/keybindings.json`), current rules and every
    /// saved change; None = this host keeps no keybindings (`host_status.keybindings` false).
    fn watch_keybindings(&self) -> OptWatch<Vec<KeybindingEntry>> {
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
        _rules: Vec<KeybindingEntry>,
        _if_absent: bool,
    ) -> BoxCmdRes<Vec<KeybindingEntry>> {
        Err(not_available_boxed(
            "keyboard shortcuts are not kept by this host",
        ))
    }
    /// Live host-wide computer-use control state, current value and every change.
    fn watch_computer_use_state(&self) -> OptWatch<ComputerUseControlState> {
        None
    }
    /// The open decision items (`subscribe_inbox`, docs/structure/71 I-1), current list (or why it
    /// could not be read) and every change; None = this host serves no inbox.
    fn watch_inbox(&self) -> OptWatch<crate::core::inbox_feed::InboxState> {
        None
    }
    /// The bot attention feed (`subscribe_attention`, docs/structure/71 I-2): wakes with the newest
    /// event sequence on every new event.
    fn watch_attention(&self) -> WatchRx<u64>;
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
    fn auto_update_state(&self) -> Option<FleetAutoUpdateState> {
        None
    }
    /// Dev-to-Nightly/Release import availability and one-time prompt state; served on owner
    /// sessions (local UI and owner-paired Pen sockets).
    fn dev_import_status(&self) -> Option<DevImportStatus> {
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
    #[allow(clippy::type_complexity)] // discipline-allow: suppression-reason matches WsHost storage cleanup watch channel signature
    fn watch_storage_cleanup(&self) -> OptWatch<OptArc<StorageCleanupReport>> {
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
    fn watch_artifacts(&self) -> Option<broadcast::Receiver<ArtifactUpdate>> {
        None
    }
    /// Wakes whenever [WsHost::host_status] may have changed.
    fn watch_host_status(&self) -> WatchRx<u64>;
    /// Acquires a RAII guard while a UI/phone client subscribes to fleet feeds (`subscribe_fleet`,
    /// `subscribe_fleet_summary`, `subscribe_fleet_usage`) so Client-Gated Star wakes immediately.
    fn register_fleet_observer(&self) -> Option<Box<dyn Any + Send + Sync>> {
        None
    }
    /// Whether any UI/phone client currently holds a fleet feed subscription on this host.
    fn has_fleet_observers(&self) -> bool {
        false
    }
    /// The host's markdown-first memory service (Lane MS-H); None = memory not wired.
    fn memory(&self) -> OptArc<crate::memory::MemoryService> {
        None
    }
    /// Live 500ms-debounced memory status snapshots for `subscribe_memory`.
    fn watch_memory_status(&self) -> OptWatch<MemoryStatusSnapshot> {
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
    async fn query_usage(&self, _refresh: bool) -> Option<UsageLedgerSnapshot> {
        None
    }
    /// A `query_usage` with `machine` (Some: that Pen-linked machine's ledger, read over Pen 2) or
    /// `fleet` (None: this host's ledger and every reachable peer's, merged), with the report naming
    /// the machines the ledger covers (host status `remoteUsageLedger`).
    async fn query_usage_scoped(
        &self,
        machine: Option<MachineRef>,
        refresh: bool,
    ) -> Result<(UsageLedgerSnapshot, UsageLedgerScopeReport), CommandError> {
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
    fn pen_links(&self) -> OptArc<PenLinks> {
        None
    }
    /// One-shot host diagnostics snapshot (`GET /diagnostics`, `host.diagnostics`); None when unavailable.
    async fn diagnostics_snapshot(
        &self,
        _opts: HostDiagnosticsOptions,
    ) -> Option<HostDiagnosticsSnapshot> {
        None
    }
    /// Builds a host-assembled, double-scrubbed problem report bundle (`POST /diagnostics/problem-report`).
    async fn build_problem_report(
        &self,
        _request: ProblemReportRequest,
    ) -> Option<ProblemReportBundle> {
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
    fn peer_dialer(&self) -> OptArc<dyn crate::mcp::remote_dispatch::PeerDialer> {
        None
    }
    /// Forward one thread-scoped remote panel frame (Files, terminal, Git/VCS) to `machine`.
    async fn remote_panel_rpc(
        &self,
        _m: &MachineRef,
        _f: ClientFrame,
    ) -> Result<(Value, MachineRef), CommandError> {
        Err(not_available(
            "remote panels are not available on this host",
        ))
    }
    /// Forward one machine-scoped remote settings or provider frame to `machine`.
    async fn remote_settings_rpc(
        &self,
        _m: &MachineRef,
        _f: ClientFrame,
    ) -> Result<(Value, MachineRef), CommandError> {
        Err(not_available(
            "remote settings are not available on this host",
        ))
    }
    /// Forward a person's Add project frame (`browse_directory`, `open_project_folder`,
    /// `create_project`) to `machine` (lane RP); its `command_result.value` on success.
    async fn remote_projects_rpc(
        &self,
        _m: &MachineRef,
        _f: ClientFrame,
    ) -> Result<Value, CommandError> {
        Err(not_available(
            "adding a project on another machine is not available on this host",
        ))
    }
    /// A URL of this host for a file of a thread on `machine` (`workspace_asset_url` /
    /// `create_asset_url` with `machine`): that machine mints it, this host serves its bytes (H3).
    async fn remote_asset_url(&self, _machine: &MachineRef, _frame: ClientFrame) -> CommandReply {
        Err(not_available(
            "files of another machine are not available on this host",
        ))
    }
    /// The live fleet snapshot (lane C's fleet frame; stage A: this device alone, lane R-E).
    /// None = not known yet (the feed waits); Err = the feed is off on this host, with the reason.
    /// Wakes with [WsHost::watch_host_status].
    fn fleet(&self) -> Option<Result<FleetSnapshot, String>> {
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
    fn fleet_usage(&self) -> Option<Result<Vec<FleetMachineUsage>, String>> {
        None
    }
    /// `host_status.fleetUsage`: this host serves `subscribe_fleet_usage`.
    fn serves_fleet_usage(&self) -> bool {
        false
    }
    /// `host_status.lanConnections` (docs/design/pen-lan-off.md): None on a host that does not drive Pen's switch, so
    /// the UI shows no switch there.
    fn lan_connections_status(&self) -> Option<LanConnectionsStatus> {
        None
    }
    /// Wakes when connections on this network change (a lease, Pen's listener report or advice), so host_status
    /// follows them. None where [Self::lan_connections_status] is None.
    fn watch_lan_connections(&self) -> OptWatch<u64> {
        None
    }
    /// Remote cards (R-D): what a `subscribe_cards` with `includeRemote` gets besides the local
    /// cards. None = this host holds no remote cards (that subscription then gets local cards only).
    fn remote_cards(&self) -> OptArc<goat2_mesh::remote::RemoteCards> {
        None
    }
    /// This machine's paired phones (R-D): the subscribe_phones feed. None = this host serves no phones.
    fn phones(&self) -> OptArc<crate::phones::Phones> {
        None
    }
    /// The desktop tab relay screen cells use (P3-S); None = this host takes no relay.
    fn screen_relay(&self) -> OptArc<crate::screen::relay::TabRelay> {
        None
    }
    /// The screen cell supervisor: `screen.app({ host })` routing and this machine's own desktop
    /// engine for another machine's remote app calls. None = no desktop automation here.
    fn desktop_screen_supervisor(&self) -> OptArc<crate::screen::supervisor::Supervisor> {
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
    fn connectors_service(&self) -> OptArc<crate::connectors::ConnectorService> {
        None
    }
    /// The chats here whose Google Workspace mark limits where they may be sent.
    fn google_workspace_marks(&self) -> Vec<GoogleWorkspaceMark> {
        Vec::new()
    }
    /// Looks through one marked chat again for a person, and clears what they ask to clear.
    fn review_google_workspace_mark(
        &self,
        _request: &GoogleWorkspaceMarkReviewRequest,
    ) -> Result<GoogleWorkspaceMarkReview, WorkspaceMarkError> {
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
        _id: &str,
        _fp: &str,
        _ok: bool,
    ) -> Result<GoogleAiTransferPolicyState, TransferCommandError> {
        Err(TransferCommandError::Unavailable)
    }
    /// Records or clears a person's word that an instance's current Gemini key is on paid billing.
    fn set_google_ai_transfer_paid_key(
        &self,
        _id: &str,
        _fp: &str,
        _ok: bool,
    ) -> Result<GoogleAiTransferPolicyState, TransferCommandError> {
        Err(TransferCommandError::Unavailable)
    }
    /// Live 1st-party channel connection status summaries (Slack, Discord, Telegram) for Connectors Hub.
    fn connector_channel_summaries(&self) -> Vec<goat2_contracts::ConnectorChannelSummary> {
        crate::connectors::catalog::default_channel_summaries(false, false, false)
    }
    /// This host's test-only overflow trigger (the mesh test switch, debug builds only); None everywhere else.
    fn overflow_trigger(&self) -> OptArc<crate::ws::OverflowTrigger> {
        None
    }
    /// This machine's MachineRef (the R-E device id and name), as a peer stream's mesh_hello names it. None = not
    /// known (the peer router then serves no stream).
    fn this_machine(&self) -> Option<MachineRef> {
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
        _epoch: u64,
        _seq: u64,
    ) -> Option<Vec<goat2_mesh::live_heads::LiveHeadDelta>> {
        None
    }
    /// The providers list as it is now, without subscribing (subscribing starts the initial
    /// probes).
    fn current_providers(&self) -> ProviderList {
        None
    }
    /// Record how long the host itself was stalled, so silent-connection checks can ignore it.
    fn stalled_ms_since(&self, _since: Instant) -> u64 {
        0
    }
    /// A thread's agent cursor (lane P3-K): the latest snapshot of each live target, then every later
    /// coalesced snapshot. The default is a host without a cursor (empty, already closed).
    fn watch_cursor(
        &self,
        thread_id: &ThreadId,
    ) -> (
        Vec<AgentCursorSnapshot>,
        mpsc::UnboundedReceiver<AgentCursorSnapshot>,
    ) {
        let _ = thread_id;
        (Vec::new(), mpsc::unbounded_channel().1)
    }
    /// The thread's current next-prompt suggestion, sent to a UI subscriber after its replay;
    /// later changes arrive as [crate::api::ThreadLive::PromptSuggestion]. Default: none.
    fn prompt_suggestion(&self, _thread_id: &ThreadId) -> Option<PromptSuggestion> {
        None
    }
    /// The thread's running native subagents and workflows, sent to a UI subscriber after its
    /// replay; later changes arrive as [crate::api::ThreadLive::LiveWork]. Default: none.
    fn live_work(&self, _thread_id: &ThreadId) -> OptArc<ThreadLiveWork> {
        None
    }
    /// Live desktop computer-use preview frames hub (`subscribe_preview_frames`);
    /// `None` when live frame capture is not wired on this host.
    fn preview_frames(&self) -> OptArc<crate::cua::live_frames::LiveFramesHub> {
        None
    }
    /// Live GOAT browser preview frames hub (`subscribe_preview_frames` with `surface: "browser"`);
    /// `None` when live browser frame capture is not wired on this host.
    fn browser_preview_frames(&self) -> OptArc<crate::screen::live_frames::BrowserLiveFramesHub> {
        None
    }
    /// The host's terminals (lane P3-T); `None` = this host serves no terminal frames.
    fn terminals(&self) -> OptArc<crate::terminal::TerminalService> {
        None
    }
    /// Turn checkpoints and Changes tab diffs (lane P3-D); `None` = this host serves no `vcs_*`
    /// frames.
    fn checkpoints(&self) -> OptArc<crate::checkpoint::CheckpointService> {
        None
    }
    /// The host's thread boards (capability [goat2_contracts::BOARD_WS_CAPABILITY]); `None` = this
    /// host serves no board frames.
    fn board(&self) -> OptArc<crate::board::HostBoardRuntime> {
        None
    }
    /// The peer on which this owner launched the member, from the host dispatch ledger.
    fn board_peer_name(&self, _owner: &ThreadId, _thread: &ThreadId) -> Option<String> {
        None
    }
    /// The host resolves trust from the thread's full lineage. Without a resolver, refuse joins.
    fn board_partition(&self, _thread: &ThreadId) -> Option<BoardTrustPartition> {
        None
    }
    /// Keep a Hub-owned board write admitted through commit. Ordinary boards need no guard.
    async fn begin_board_write(
        &self,
        _board: &BoardId,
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
        _board: &BoardId,
    ) -> crate::board::BoardServiceResult<BoardStatusResult> {
        Err(crate::board::BoardServiceError::new(
            goat2_contracts::BoardErrorCode::NotFound,
            "board service unavailable",
        ))
    }
    /// Explicit operator/CLI wake doorbell for a board's owner or a named member.
    async fn board_wake(
        &self,
        _input: BoardWakeInput,
    ) -> crate::board::BoardServiceResult<BoardWakeResult> {
        Err(crate::board::BoardServiceError::new(
            goat2_contracts::BoardErrorCode::Busy,
            "board wake unavailable on this host",
        ))
    }
    /// Whether the thread still works in its folder: a run, a run start, an open ask or resend, a
    /// worktree being prepared, or live subagents after its run ended (host-core `card_is_busy`).
    /// A host without that runtime state answers true, so a checkpoint file restore refuses.
    fn card_runtime_busy(&self, _card: &ThreadCard) -> bool {
        true
    }
    /// Forge, PR, and local Git actions coordinator (lane P3-G); `None` = this host serves no
    /// forge or Git action frames.
    fn forge(&self) -> OptArc<crate::forge::host::ForgeHost> {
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
    fn code_joins(&self) -> Vec<CodeJoinRequest> {
        Vec::new()
    }
    /// Machines waiting for owner approval to join this account's locked mesh: sent as
    /// `host_status.accountJoinApprovals` to local desktop UI windows only (never phones).
    fn account_join_approvals(&self) -> Vec<AccountJoinApprovalRequest> {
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
    fn assets(&self) -> OptArc<AssetService> {
        None
    }

    /// Attachment upload service (C5-36); none in hosts built without it (test doubles).
    fn uploads(&self) -> OptArc<crate::assets::uploads::AttachmentUploads> {
        None
    }

    /// The artifact render service (GOAT Artifacts P1-C), for the routes a phone or the owner's
    /// hosted web reads a render through (ART-UX); none while the store is off or in test doubles.
    fn artifact_render(&self) -> OptArc<goat2_host_assets::artifact_render::ArtifactRenderService> {
        None
    }

    /// The hub of the installed GOAT apps; none in hosts built without it (test doubles).
    fn apps(&self) -> OptArc<crate::apps::AppsHub> {
        None
    }

    /// The host's files service (lane P3-F): folder listings and open-folder watches. Every host
    /// shares the process's one service; it watches nothing until a Files tab asks.
    fn files(&self) -> Arc<crate::files::FilesService> {
        crate::files::FilesService::shared()
    }
    /// The host's own data folder, which a workspace file read never returns (v1
    /// `isServerInternalPath`: tokens and keys live there). None for a host without one.
    fn files_internal_dir(&self) -> Option<PathBuf> {
        None
    }
    /// Reserves `client_request_id` for a read served outside the command path (lane P3-F file
    /// reads and asset URLs): a key already used with other arguments, or by another command, is an
    /// `idempotency_conflict`; an identical repeat is allowed and runs again.
    // CommandError passes clippy's 128-byte limit once serde_json/preserve_order is unified (see
    // core/commands.rs).
    #[allow(clippy::result_large_err)] // discipline-allow: suppression-reason matches WsHost CommandError boundary until preserve_order is unified
    async fn reserve_read(&self, _cid: &str, _args: Value) -> Result<(), CommandError> {
        Ok(())
    }
    /// A cards subscription's first frames (every card, then `cards_caught_up`) went out. Work
    /// that must not touch the start-up budget starts here (the search backfill, P5-S).
    fn cards_caught_up(&self) {}
    /// Handle one authenticated Pen 2 peer RPC request (`/mesh/rpc`).
    async fn handle_peer_rpc(&self, peer: &Peer, request: PeerRpcRequest) -> PeerRpcResponse {
        let _ = peer;
        PeerRpcResponse::err(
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
        peer: &Peer,
        request: PeerRpcRequest,
        _access: &Arc<PeerAccess>,
    ) -> PeerRpcResponse {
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
        _machine: &MachineRef,
        _request: crate::vcs_refs::ListRefsRequest,
    ) -> Result<VcsListRefsResult, CommandError> {
        Err(not_available(
            "Remote branch listing is not available on this host",
        ))
    }
    /// Current Remote MCP Connect status, settings, tunnel state, and active grant metadata.
    async fn remote_mcp_status(&self) -> Result<Value, RemoteMcpHttpError> {
        Err(RemoteMcpHttpError::not_supported())
    }
    /// The MCP OAuth broker behind `/api/mcp/oauth/*` (W4-5); None leaves those routes unmounted.
    fn mcp_oauth_api(&self) -> OptArc<dyn crate::mcp_oauth::McpOAuthApi> {
        None
    }
    /// Whether this host stops Google Workspace data from reaching an AI provider the person did not
    /// allow. True only from a host that enforces it on every send. Reporting the policy, or its
    /// fingerprint, is not enough.
    fn google_ai_transfer_enforced(&self) -> bool {
        false
    }
    /// The confirmed disconnect of Google Workspace connectors.
    fn google_disconnect_api(&self) -> OptArc<dyn crate::google_disconnect::GoogleDisconnectApi> {
        None
    }
    /// Loopback channel OAuth callback handler (`/api/channels/oauth/callback`).
    fn channel_oauth_callback_api(&self) -> OptArc<dyn ChannelOAuthCallbackApi> {
        None
    }
    /// Update opt-in Remote MCP settings (`enabled`, `defaultScope`, `gatewayUrl`) and reconcile
    /// the outbound WebSocket tunnel immediately.
    async fn remote_mcp_update_settings(&self, _body: Value) -> Result<Value, RemoteMcpHttpError> {
        Err(RemoteMcpHttpError::not_supported())
    }
    /// Mint a new Remote MCP grant via `auth.trygoat.ai` and return `{ grant, token }` once.
    async fn remote_mcp_create_grant(&self, _body: Value) -> Result<Value, RemoteMcpHttpError> {
        Err(RemoteMcpHttpError::not_supported())
    }
    /// Revoke a single Remote MCP grant via `auth.trygoat.ai`.
    async fn remote_mcp_revoke_grant(&self, _grant_id: &str) -> Result<Value, RemoteMcpHttpError> {
        Err(RemoteMcpHttpError::not_supported())
    }
    /// Revoke all Remote MCP grants for this host and immediately tear down any active tunnel.
    async fn remote_mcp_revoke_all(&self) -> Result<Value, RemoteMcpHttpError> {
        Err(RemoteMcpHttpError::not_supported())
    }
}
