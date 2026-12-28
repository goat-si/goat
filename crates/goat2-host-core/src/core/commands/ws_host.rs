//! The [WsHost] implementation the WebSocket router and MCP host call.

use super::*;
use goat2_host_ports::core::workspace_data::WorkspaceData as _;

mod pool_status;

impl Host {
    pub(super) fn project_card_mode(&self, card: ThreadCard) -> ThreadCard {
        let mut card = self.with_fence(card);
        if card.machine.is_none() {
            card.interaction_mode = Some(if self.supplied_card_in_plan_mode(&card) {
                goat2_contracts::ProviderInteractionMode::Plan
            } else {
                goat2_contracts::ProviderInteractionMode::Default
            });
        }
        card
    }
}

#[async_trait]
impl WsHost for Host {
    fn fleet_hub_enabled(&self) -> bool {
        self.bot_runtime().fleet_hub_enabled(self)
    }

    fn relay_telemetry(&self) -> Option<goat2_fleet::RelayTrafficCounters> {
        self.inner
            .mesh
            .with_pen_links(|links| links.map(|links| links.aggregate_relay_counters()))
    }
    fn storage_measure_dir(&self) -> Option<std::path::PathBuf> {
        Some(self.inner.opts.data_dir.clone())
    }
    fn bot_api_data_dir(&self) -> Option<std::path::PathBuf> {
        Some(self.inner.opts.data_dir.clone())
    }
    async fn clean_build_outputs(
        &self,
        dry_run: bool,
    ) -> Result<goat2_contracts::BuildOutputCleanup, CommandError> {
        let cleaned = match &self.inner.opts.worktree_runtime {
            Some(runtime) => runtime.clean_build_outputs(self, dry_run).await,
            None => Err("this host has no worktrees".to_owned()),
        };
        cleaned.map_err(|why| command_error(Reason::NotAvailable, why))
    }
    fn codex_hooks_served(&self) -> bool {
        true
    }
    async fn codex_hooks(
        &self,
        request: goat2_contracts::CodexHooksRequest,
    ) -> Option<Result<goat2_contracts::CodexHooksResult, CommandError>> {
        let tid = match &request {
            goat2_contracts::CodexHooksRequest::List { thread_id, .. }
            | goat2_contracts::CodexHooksRequest::Update { thread_id, .. } => thread_id.clone(),
        };
        let cwd = match tid {
            Some(ref id) => self
                .thread_media_context(id)
                .await
                .and_then(|ctx| ctx.workspace_root)
                .map(|p| p.display().to_string()),
            None => None,
        };
        Some(
            self.inner
                .providers
                .handle_codex_hooks(self, request, cwd)
                .await
                .map_err(super::providers::provider_refusal),
        )
    }
    fn asset_service(&self) -> Option<Arc<crate::assets::AssetService>> {
        Some(self.inner.files.assets().clone())
    }
    fn connectors_service(&self) -> Option<Arc<goat2_host_ports::connectors::ConnectorService>> {
        self.inner.mcp.connectors().cloned()
    }
    fn google_ai_transfer_enforced(&self) -> bool {
        self.enforces_google_ai_transfer()
    }
    fn google_workspace_marks(&self) -> Vec<goat2_contracts::GoogleWorkspaceMark> {
        self.workspace_marks()
    }
    fn review_google_workspace_mark(
        &self,
        request: &goat2_contracts::GoogleWorkspaceMarkReviewRequest,
    ) -> Result<goat2_contracts::GoogleWorkspaceMarkReview, goat2_host_ports::api::WorkspaceMarkError>
    {
        self.review_workspace_mark(request)
    }
    fn google_ai_transfer_states(&self) -> goat2_host_ports::api::TransferStates {
        self.google_ai_transfer_all()
    }
    fn keeps_chat_text_here(&self, thread: &ThreadId) -> bool {
        self.keeps_workspace_data(thread)
    }
    fn set_google_ai_transfer_consent(
        &self,
        connector_id: &str,
        fingerprint: &str,
        consented: bool,
    ) -> Result<
        goat2_contracts::GoogleAiTransferPolicyState,
        goat2_host_ports::api::TransferCommandError,
    > {
        self.google_ai_transfer_consent(connector_id, fingerprint, consented)
    }
    fn set_google_ai_transfer_paid_key(
        &self,
        provider_instance_id: &str,
        fingerprint: &str,
        attested: bool,
    ) -> Result<
        goat2_contracts::GoogleAiTransferPolicyState,
        goat2_host_ports::api::TransferCommandError,
    > {
        self.google_ai_transfer_paid_key(provider_instance_id, fingerprint, attested)
    }
    fn connector_channel_summaries(&self) -> Vec<goat2_contracts::ConnectorChannelSummary> {
        let f = self
            .bot_channels()
            .map_or((false, false, false), |m| m.connected_channel_flags());
        goat2_host_ports::connectors::catalog::default_channel_summaries(f.0, f.1, f.2)
    }
    async fn thread_media_context(&self, id: &ThreadId) -> Option<crate::api::MediaCallerContext> {
        let card = self.inner.store.card(id)?;
        let ws = crate::worktree::wiring::resolve_thread_cwd(&card)
            .await
            .ok();
        Some(crate::api::MediaCallerContext {
            workspace_root: ws.map(std::path::PathBuf::from),
            is_plan_mode: self.supplied_card_in_plan_mode(&card),
            runtime_mode: card.engine.runtime_mode,
        })
    }
    fn auto_update_state(&self) -> Option<goat2_contracts::FleetAutoUpdateState> {
        self.inner
            .auto_update
            .get()
            .and_then(|runner| runner.state())
    }
    fn reconcile_remote_card_holds(&self, links: &Arc<crate::pen_links::PenLinks>) {
        self.inner
            .mesh
            .remote_dispatch()
            .reconcile_card_holds(links);
    }
    async fn remote_list_refs(
        &self,
        machine: &goat2_contracts::MachineRef,
        request: crate::vcs_refs::ListRefsRequest,
    ) -> Result<goat2_contracts::VcsListRefsResult, CommandError> {
        crate::mcp::remote_dispatch::ui_list_refs(self, machine, request).await
    }
    async fn remote_mcp_status(&self) -> Result<Value, crate::api::RemoteMcpHttpError> {
        self.inner.mcp.remote_mcp().status().await
    }
    fn mcp_oauth_api(&self) -> Option<Arc<dyn goat2_host_ports::mcp_oauth::McpOAuthApi>> {
        Some(self.inner.mcp.oauth()?.clone())
    }
    fn google_disconnect_api(
        &self,
    ) -> Option<Arc<dyn goat2_host_ports::google_disconnect::GoogleDisconnectApi>> {
        Some(Arc::new(self.clone()))
    }
    fn channel_oauth_callback_api(
        &self,
    ) -> Option<Arc<dyn goat2_host_ports::api::ChannelOAuthCallbackApi>> {
        Some(Arc::new(self.clone()))
    }
    async fn remote_mcp_update_settings(
        &self,
        body: Value,
    ) -> Result<Value, crate::api::RemoteMcpHttpError> {
        let tools = self.mcp_tools_http()?;
        self.inner
            .mcp
            .remote_mcp()
            .update_settings(tools, body)
            .await
    }
    async fn remote_mcp_create_grant(
        &self,
        body: Value,
    ) -> Result<Value, crate::api::RemoteMcpHttpError> {
        self.inner.mcp.remote_mcp().create_grant(body).await
    }
    async fn remote_mcp_revoke_grant(
        &self,
        grant_id: &str,
    ) -> Result<Value, crate::api::RemoteMcpHttpError> {
        self.inner.mcp.remote_mcp().revoke_grant(grant_id).await
    }
    async fn remote_mcp_revoke_all(&self) -> Result<Value, crate::api::RemoteMcpHttpError> {
        self.inner.mcp.remote_mcp().revoke_all().await
    }
    fn ui_token(&self) -> String {
        self.inner.opts.ui_token.clone()
    }
    fn serves_computer_use_permissions(&self) -> bool {
        crate::cua::status::serves()
    }
    fn serves_computer_use_apps(&self) -> bool {
        self.cua_desk().is_some()
    }
    fn serves_desktop_apps(&self) -> bool {
        Host::serves_desktop_apps(self)
    }
    fn soft_delete_receipts(&self) -> Option<bool> {
        Some(Host::soft_delete_receipts_enabled(self))
    }
    fn cloud_agents(&self) -> bool {
        (self.inner.opts.cloud_runtime.as_ref()).is_some_and(|runtime| runtime.ready())
    }
    fn bot_model_policy(&self) -> bool {
        crate::bot::model_policy::enabled(self)
    }
    fn overlaid_threads(&self) -> Vec<ThreadId> {
        self.overlaid_threads()
    }
    fn read_refreshed_since(&self, card_seq: u64) -> Vec<ThreadId> {
        Host::read_refreshed_since(self, card_seq)
    }
    fn search_index(&self) -> Option<Arc<crate::search::SearchIndex>> {
        Host::search_index(self).cloned()
    }
    fn forge(&self) -> Option<Arc<crate::forge::host::ForgeHost>> {
        Some(self.inner.forge.host().clone())
    }
    fn serves_forge(&self) -> bool {
        self.inner.forge.host().serves_forge()
    }
    fn serves_secrets(&self) -> bool {
        Host::serves_secrets(self)
    }
    fn serves_slack_channel(&self) -> bool {
        crate::channels::slack_runtime::runtime(self).is_some_and(|rt| rt.serves())
    }
    fn serves_bot_channels(&self) -> bool {
        self.bot_channels_enabled()
    }
    fn serves_remote_thread_context(&self) -> bool {
        true
    }
    fn serves_bot_stall_alerts(&self) -> bool {
        self.options().bot_watchdog
    }
    fn serves_bot_stall_stop(&self) -> bool {
        self.options().bot_watchdog
    }
    fn serves_bot_work_ledger(&self) -> bool {
        crate::bot::watchdog::serves_rows(self)
    }
    fn bot_work_rows(&self, bot_id: &goat2_contracts::BotId) -> Vec<goat2_contracts::BotWorkRow> {
        if !crate::bot::watchdog::serves_rows(self) || self.roster_bot(bot_id).is_none() {
            return Vec::new();
        }
        crate::bot::watchdog::work_rows(self, bot_id)
    }
    fn proactive_status(&self) -> Option<Arc<goat2_contracts::ProactiveStatusSnapshot>> {
        self.bot_runtime().proactive_status(self)
    }
    fn serves_ssh_connect(&self) -> bool {
        true
    }
    fn serves_bot_proposals(&self) -> bool {
        self.options().bot_proposals_enabled
    }
    fn serves_bot_tools(&self) -> bool {
        self.inner.opts.bot_tools_enabled
    }
    fn serves_bot_turn_economy(&self) -> bool {
        true
    }
    fn serves_bot_cache_keepwarm(&self) -> bool {
        self.bot_runtime().cache_keepwarm_supported(self)
    }
    fn serves_machine_identity(&self) -> bool {
        true
    }
    fn serves_tailnet_peers(&self) -> bool {
        true
    }
    fn serves_code_join(&self) -> bool {
        true
    }
    fn serves_machine_invite(&self) -> bool {
        true
    }
    fn code_joins(&self) -> Vec<goat2_contracts::CodeJoinRequest> {
        let sched = self.inner.sched.clone();
        self.code_join_state()
            .waiting(&self.inner.opts.data_dir, Arc::new(move || sched.touch()))
    }
    fn account_join_approvals(&self) -> Vec<goat2_contracts::AccountJoinApprovalRequest> {
        let sched = self.inner.sched.clone();
        self.code_join_state()
            .account_joins()
            .waiting(&self.inner.opts.data_dir, Arc::new(move || sched.touch()))
    }
    fn memory(&self) -> Option<Arc<crate::memory::MemoryService>> {
        Some(self.inner.secrets.memory().clone())
    }
    fn watch_memory_status(
        &self,
    ) -> Option<tokio::sync::watch::Receiver<goat2_contracts::MemoryStatusSnapshot>> {
        Some(self.inner.secrets.memory().watch_status())
    }
    fn peer_device_id(&self, pen_node_id: &str) -> Option<String> {
        let links = self.inner.mesh.pen_links()?;
        links
            .bound_members()
            .into_iter()
            .find(|(nid, _, _)| nid == pen_node_id)
            .map(|(_, dev, _)| dev)
    }
    fn peer_dialer(&self) -> Option<Arc<dyn crate::mcp::remote_dispatch::PeerDialer>> {
        self.inner.mesh.remote_dispatch().current_dialer()
    }
    async fn remote_panel_rpc(
        &self,
        machine: &goat2_contracts::MachineRef,
        frame: goat2_contracts::ClientFrame,
    ) -> Result<(serde_json::Value, goat2_contracts::MachineRef), CommandError> {
        Box::pin(crate::mcp::remote_dispatch::ui_thread_panel(
            self, machine, frame,
        ))
        .await
    }
    async fn remote_settings_rpc(
        &self,
        machine: &goat2_contracts::MachineRef,
        frame: goat2_contracts::ClientFrame,
    ) -> Result<(serde_json::Value, goat2_contracts::MachineRef), CommandError> {
        Box::pin(crate::mcp::remote_dispatch::ui_remote_settings(
            self, machine, frame,
        ))
        .await
    }
    async fn remote_projects_rpc(
        &self,
        machine: &goat2_contracts::MachineRef,
        frame: goat2_contracts::ClientFrame,
    ) -> Result<serde_json::Value, CommandError> {
        Box::pin(crate::mcp::remote_dispatch::ui_remote_projects(
            self, machine, frame,
        ))
        .await
    }
    async fn remote_asset_url(
        &self,
        machine: &goat2_contracts::MachineRef,
        frame: goat2_contracts::ClientFrame,
    ) -> CommandReply {
        if crate::mcp::remote_dispatch::resolve_target_machine(self, machine).is_none() {
            return Err(command_error(
                Reason::InvalidRequest,
                "this machine's own files are not opened through another machine",
            ));
        }
        Box::pin(crate::mcp::remote_dispatch::ui_asset_url(
            self, machine, frame,
        ))
        .await
    }
    fn files_internal_dir(&self) -> Option<std::path::PathBuf> {
        Some(self.inner.opts.data_dir.clone())
    }
    /// Lane P3-F reads (`workspace_read_file`, `workspace_asset_url`): the key is reserved with a
    /// keyed digest of the arguments, as `handoff_take_over` reserves its key, and an identical
    /// repeat runs again; nothing of the answer is cached. Admitted under the command lock (and the
    /// refresh admission lock), as every command is: a command holding the lock has either cached
    /// its key or registered it in flight before a read can look, so the two never both run on one
    /// key (lane C review on be147f7).
    #[allow(clippy::result_large_err)] // reason: large error type kept as is
    async fn reserve_read(
        &self,
        client_request_id: &str,
        args: Value,
    ) -> Result<(), crate::api::CommandError> {
        self.reserve_read_now(client_request_id, args).await
    }

    fn store(&self) -> Arc<dyn ThreadStore> {
        self.inner.store.clone()
    }

    fn bots(&self) -> Vec<BotProfile> {
        self.project_bots(true)
    }

    fn bot_event_visible(&self, id: &BotId) -> bool {
        !self.hub_managed() || self.roster_bot(id).is_some()
    }

    fn serve_card(&self, card: ThreadCard) -> ThreadCard {
        let card = self.project_card_mode(card);
        crate::bot::attention::serve(self, card)
    }

    fn serve_snapshot_card(&self, card: ThreadCard) -> (ThreadCard, bool) {
        let card = self.project_card_mode(card);
        crate::bot::attention::serve_snapshot(self, card)
    }

    fn refresh_snapshot_cards(&self, threads: Vec<ThreadId>) {
        crate::bot::attention::refresh_snapshots(self, threads);
    }

    fn watch_cards(&self) -> broadcast::Receiver<CardUpdate> {
        self.inner.cards_tx.subscribe()
    }

    fn watch_thread(
        &self,
        thread_id: &ThreadId,
    ) -> (broadcast::Receiver<ThreadLive>, Vec<StreamingItem>) {
        self.watch(thread_id)
    }
    fn open_thread_view(&self, thread_id: &ThreadId) -> Option<Box<dyn Send + Sync>> {
        Some(Box::new(
            self.inner
                .mesh
                .remote_dispatch()
                .view_thread(self, thread_id),
        ))
    }
    fn open_remote_thread_view(&self) -> Option<Box<dyn crate::api::RemoteThreadView>> {
        Some(Box::new(
            self.inner.mesh.remote_dispatch().open_remote_view(self),
        ))
    }
    fn thread_child_machines(
        &self,
        thread_id: &ThreadId,
        devices: &[String],
    ) -> Vec<serde_json::Value> {
        self.inner
            .mesh
            .remote_dispatch()
            .thread_child_machines(self, thread_id, devices)
    }
    fn mesh_bound_devices(&self) -> Vec<String> {
        self.inner
            .mesh
            .with_pen_links(|links| links.map(|links| links.bound_devices(64)))
            .unwrap_or_default()
    }

    fn live_streams(
        &self,
        thread_id: &ThreadId,
        streams: &[u64],
    ) -> std::collections::HashSet<u64> {
        Host::live_streams(self, thread_id, streams)
    }

    fn running_items(&self, thread_id: &ThreadId) -> Vec<Arc<goat2_contracts::TurnItem>> {
        let order = self.publish_order(thread_id);
        let _ordered = goat2_thread_store::lock_off_async_workers(&order).expect("publish order");
        self.inner
            .live
            .lock()
            .expect("live")
            .get(thread_id)
            .map(|live| live.running_items.values().cloned().collect())
            .unwrap_or_default()
    }

    fn item_is_running(&self, thread_id: &ThreadId, item: &Arc<goat2_contracts::TurnItem>) -> bool {
        // No publish-order lock: appends hold it across the store write, and this runs per live
        // frame per subscriber. A completion appended but not yet published can let one start
        // through; its item.completed line follows in the same queue and the web drops the row.
        self.inner
            .live
            .lock()
            .expect("live")
            .get(thread_id)
            .and_then(|live| live.running_items.get(&item.id))
            .is_some_and(|current| Arc::ptr_eq(current, item))
    }

    fn live_work(&self, thread_id: &ThreadId) -> Option<Arc<goat2_contracts::ThreadLiveWork>> {
        Host::live_work(self, thread_id)
    }

    async fn command(&self, command: Command) -> CommandReply {
        handle(self, command).await
    }

    async fn command_from_connection(
        &self,
        conn_id: u64,
        conn_alive: Arc<std::sync::atomic::AtomicBool>,
        command: Command,
    ) -> CommandReply {
        let result = handle_for_connection(self, conn_id, Some(conn_alive), command, false).await;
        crate::send_trace::finish_command(self.inner.diagnostics.as_ref(), &result);
        result
    }

    async fn sealed_secret_command(
        &self,
        sender: crate::api::SealedSender,
        command: Command,
    ) -> CommandReply {
        if matches!(command, Command::RemoteVault { .. }) {
            return Box::pin(remote_vault::from_connection(self, sender, command)).await;
        }
        Box::pin(secret_intake::from_connection(self, sender, command)).await
    }

    async fn command_from_phone_connection(
        &self,
        conn_id: u64,
        conn_alive: Arc<std::sync::atomic::AtomicBool>,
        command: Command,
    ) -> CommandReply {
        let authorization = if is_remote_control(self, &command) {
            Ok(())
        } else {
            authorize_phone_workspace_change(self, &command).await
        };
        let mut result = match authorization {
            Ok(()) => handle_for_connection(self, conn_id, Some(conn_alive), command, true).await,
            Err(error) => Err(error),
        };
        if let Ok(value) = result.as_mut() {
            goat2_host_ports::scheduled_tasks::edit::strip_nonlocal_scheduled_task_fields(value);
        }
        crate::send_trace::finish_command(self.inner.diagnostics.as_ref(), &result);
        result
    }

    fn disconnect_ui(&self, conn_id: u64) {
        self.artifact_render_disconnect(conn_id);
        if self.inner.bot.presence().disconnect(conn_id)
            && let Some(doorbell) = self.inner.doorbell.get()
        {
            doorbell.flush_held_on_away();
        }
        if let Some(links) = self.inner.mesh.pen_links_expect() {
            links.disconnect_ui(conn_id);
        }
    }

    fn acquire_remote_keep_awake_lease(&self) -> Option<goat2_host_kit::keep_awake::ActivityLease> {
        self.keep_awake_activity_leases().acquire_default()
    }

    fn update_presence(
        &self,
        conn_id: u64,
        is_phone: bool,
        update: goat2_host_kit::presence_registry::PresenceUpdate,
    ) {
        if self.inner.bot.presence().update(conn_id, is_phone, update)
            && let Some(doorbell) = self.inner.doorbell.get()
        {
            doorbell.flush_held_on_away();
        }
    }

    fn notification_dismissals(&self) -> Option<crate::api::DismissReceiver> {
        Some(self.inner.bot.presence().dismissals().subscribe())
    }

    fn watch_providers(&self) -> tokio::sync::watch::Receiver<crate::providers::ProviderList> {
        self.providers_subscribe()
    }

    fn takes_sealed_answers(&self) -> bool {
        self.secret_intake().is_some()
    }

    fn provider_handoff(&self) -> bool {
        self.inner.opts.provider_handoff
    }

    fn watch_projects(
        &self,
    ) -> Result<tokio::sync::watch::Receiver<Vec<goat2_contracts::Project>>, String> {
        match self.inner.forge.projects() {
            Ok(projects) => Ok(projects.subscribe()),
            Err(reason) => Err(reason.clone()),
        }
    }

    fn watch_project_clones(
        &self,
    ) -> tokio::sync::watch::Receiver<Vec<goat2_contracts::ProjectCloneSnapshot>> {
        Host::watch_project_clones(self)
    }
    fn start_project_clone(
        &self,
        req: crate::projects::StartProjectCloneRequest,
    ) -> Result<goat2_contracts::ProjectCloneStarted, Box<goat2_contracts::CommandError>> {
        Host::start_project_clone(self, req)
    }
    async fn cancel_project_clone(
        &self,
        id: &str,
    ) -> Option<goat2_contracts::ProjectCloneActionResult> {
        Some(Host::cancel_project_clone(self, id).await)
    }

    fn watch_settings(&self) -> tokio::sync::watch::Receiver<goat2_contracts::HostSettings> {
        self.inner.settings.watch()
    }
    fn settings_read_issue(&self) -> Option<goat2_contracts::HostSettingsReadIssue> {
        self.inner.settings.read_issue()
    }

    fn live_access(&self) -> Option<goat2_host_kit::live_access::LiveAccessFence> {
        Some(self.inner.settings.live_access())
    }

    fn watch_appearance(
        &self,
    ) -> Option<tokio::sync::watch::Receiver<goat2_contracts::ClientAppearanceSettings>> {
        Some(self.inner.appearance.watch_client())
    }

    fn appearance_store(&self) -> Option<Arc<crate::appearance::AppearanceStore>> {
        Some(self.inner.appearance.clone())
    }

    fn update_appearance(
        &self,
        patch: goat2_contracts::ClientAppearancePatch,
    ) -> Result<goat2_contracts::ClientAppearanceSettings, Box<crate::api::CommandError>> {
        use crate::appearance::AppearanceUpdateError;
        self.inner
            .appearance
            .update_person_appearance(patch)
            .map_err(|error| match error {
                AppearanceUpdateError::Invalid(why) => Box::new(crate::api::command_error(
                    crate::api::Reason::InvalidParams,
                    why,
                )),
                AppearanceUpdateError::NotSaved(why) => Box::new(crate::api::command_error(
                    crate::api::Reason::NotAvailable,
                    why,
                )),
            })
    }

    fn watch_computer_use_state(
        &self,
    ) -> Option<tokio::sync::watch::Receiver<goat2_contracts::ComputerUseControlState>> {
        Some(self.inner.screen.computer_use_state().subscribe())
    }

    fn read_client_preferences(
        &self,
    ) -> Result<goat2_contracts::ClientPreferences, Box<crate::api::CommandError>> {
        self.inner.appearance.read_preferences().map_err(|e| {
            Box::new(crate::api::command_error(
                crate::api::Reason::NotAvailable,
                e,
            ))
        })
    }
    fn update_client_preferences(
        &self,
        patch: goat2_contracts::ClientPreferencesPatch,
    ) -> Result<goat2_contracts::ClientPreferences, Box<crate::api::CommandError>> {
        self.checked_client_preferences_update(patch)
    }
    async fn wait_operational(&self) -> Result<(), String> {
        self.inner.sched.startup.wait_operational().await
    }
    fn main_bot_model_chosen_by_person(&self) -> Option<bool> {
        let bot = self.roster_main()?;
        Some(!crate::bot::registry::default_model_chosen_by_host(
            self, &bot,
        ))
    }

    fn watch_keybindings(
        &self,
    ) -> Option<tokio::sync::watch::Receiver<Vec<goat2_contracts::KeybindingEntry>>> {
        Some(self.inner.appearance.watch_keybindings())
    }

    fn keybindings_config_path(&self) -> Option<String> {
        Some(
            self.inner
                .appearance
                .keybindings_path()
                .to_string_lossy()
                .into_owned(),
        )
    }

    fn save_keybindings(
        &self,
        rules: Vec<goat2_contracts::KeybindingEntry>,
        if_absent: bool,
    ) -> Result<Vec<goat2_contracts::KeybindingEntry>, Box<crate::api::CommandError>> {
        use crate::appearance::KeybindingsSaveError;
        self.inner
            .appearance
            .save_keybindings(rules, if_absent)
            .map_err(|error| match error {
                KeybindingsSaveError::Invalid(why) => Box::new(crate::api::command_error(
                    crate::api::Reason::InvalidParams,
                    why,
                )),
                KeybindingsSaveError::NotSaved(why) => Box::new(crate::api::command_error(
                    crate::api::Reason::NotAvailable,
                    why,
                )),
            })
    }

    fn preview_frames(&self) -> Option<Arc<crate::cua::live_frames::LiveFramesHub>> {
        self.inner.opts.preview_frames.clone()
    }

    fn browser_preview_frames(
        &self,
    ) -> Option<Arc<crate::screen::live_frames::BrowserLiveFramesHub>> {
        Some(self.inner.screen.browser_preview_frames().clone())
    }

    fn watch_inbox(
        &self,
    ) -> Option<tokio::sync::watch::Receiver<crate::core::inbox_feed::InboxState>> {
        self.inner.bot.inbox_feed().watch()
    }

    fn watch_attention(&self) -> tokio::sync::watch::Receiver<u64> {
        crate::bot::alerts::watch(self)
    }

    fn attention_after(
        &self,
        sequence: u64,
    ) -> Result<crate::api::AttentionPage, crate::bot::alerts::AlertsError> {
        // P2-E's store decides the page and its gap in one step under its lock, from its
        // recorded lost ranges (C5-22, C5-29).
        let page = crate::bot::alerts::page_after(self, sequence)?;
        Ok(crate::api::AttentionPage {
            gap: page
                .gap
                .map(|(from, to)| goat2_contracts::AttentionGap { from, to }),
            events: page.events,
        })
    }

    fn host_status(&self) -> Option<crate::api::HostStatusValue> {
        let pool = pool_status::read(self)?;
        let (pressure, disk) = self.pressure().to_contract();
        let admission = self.admission();
        Some(crate::api::HostStatusValue {
            pressure,
            disk,
            admission: goat2_contracts::HostAdmission {
                running: u32::try_from(admission.running).unwrap_or(u32::MAX),
                waiting: u32::try_from(admission.waiting).unwrap_or(u32::MAX),
                // The contract lists at most 1000; waiting stays the true count.
                waiting_thread_ids: admission.held_by_pressure.into_iter().take(1000).collect(),
                max_runs: admission
                    .max_runs
                    .map(|m| u32::try_from(m).unwrap_or(u32::MAX)),
            },
            screen_relay_ready: self.inner.screen.screen_relay().serves()
                && self.inner.screen.screen_relay().tabs_available(),
            provider_routes: self.inner.providers.routes(),
            git_text_generation: crate::git_text::ready(self),
            folders_not_responding: crate::core::folders_not_responding(),
            pool_owner: pool.owner,
            pool_main: pool.main,
            pool_brain: pool.brain,
            vault_fence: None,
        })
    }

    async fn host_status_for_feed(&self, local: bool) -> Option<crate::api::HostStatusValue> {
        // A busy state machine must never look like a transition back to standalone.
        loop {
            if let Some(mut status) = self.host_status() {
                if local {
                    status.vault_fence = self.vault_fence_status().await;
                }
                return Some(status);
            }
            if let Some(node) = self.control_plane().node() {
                node.read(|_| ()).await;
            }
        }
    }

    fn dev_import_status(&self) -> Option<goat2_contracts::DevImportStatus> {
        Host::dev_import_status(self)
    }

    fn watch_host_status(&self) -> tokio::sync::watch::Receiver<u64> {
        self.watch_admission()
    }

    fn has_fleet_observers(&self) -> bool {
        self.inner
            .mesh
            .fleet_observers()
            .load(std::sync::atomic::Ordering::Relaxed)
            > 0
    }

    fn register_fleet_observer(&self) -> Option<Box<dyn std::any::Any + Send + Sync>> {
        self.fleet_observer_guard()
    }

    fn watch_storage_cleanup(
        &self,
    ) -> Option<
        tokio::sync::watch::Receiver<
            Option<Arc<goat2_contracts::storage_cleanup::StorageCleanupReport>>,
        >,
    > {
        Some(Host::watch_storage_cleanup(self))
    }

    fn watch_storage_cleanup_run(
        &self,
    ) -> Option<tokio::sync::watch::Receiver<crate::worktree::storage::RunFeed>> {
        Some(self.inner.forge.storage_cleanup().watch_run())
    }

    fn watch_artifacts(
        &self,
    ) -> Option<tokio::sync::broadcast::Receiver<crate::api::ArtifactUpdate>> {
        self.artifact_store()
            .map(|_| self.inner.files.artifact_updates().subscribe())
    }

    fn this_machine(&self) -> Option<goat2_contracts::MachineRef> {
        self.inner.mesh.machine()?.ok()
    }

    fn live_heads_poke(&self) -> Option<goat2_mesh::live_heads::LiveHeadPoke> {
        Host::live_heads_poke(self)
    }

    fn live_heads_digest(&self) -> Option<goat2_mesh::live_heads::LiveHeadDigest> {
        Host::live_heads_digest(self)
    }

    fn live_heads_deltas_since(
        &self,
        store_epoch: u64,
        digest_seq: u64,
    ) -> Option<Vec<goat2_mesh::live_heads::LiveHeadDelta>> {
        Host::live_heads_deltas_since(self, store_epoch, digest_seq)
    }

    async fn handle_peer_rpc(
        &self,
        peer: &crate::ws::peer::Peer,
        request: crate::mcp::remote_dispatch::PeerRpcRequest,
    ) -> crate::mcp::remote_dispatch::PeerRpcResponse {
        self.answer_peer_rpc(peer, request, None).await
    }

    async fn handle_peer_rpc_with_access(
        &self,
        peer: &crate::ws::peer::Peer,
        request: crate::mcp::remote_dispatch::PeerRpcRequest,
        access: &Arc<crate::ws::peer::PeerAccess>,
    ) -> crate::mcp::remote_dispatch::PeerRpcResponse {
        self.answer_peer_rpc(peer, request, Some(access)).await
    }

    fn audit_data_dir(&self) -> Option<std::path::PathBuf> {
        Some(self.inner.opts.data_dir.clone())
    }
    fn opencodex_child_link(&self) -> Option<goat2_host_ports::opencodex_child_link::Handle> {
        Some(self.fleet_updater().child_link().clone())
    }

    fn remote_cards(&self) -> Option<Arc<goat2_mesh::remote::RemoteCards>> {
        self.inner
            .mesh
            .remote_links()
            .get()
            .map(|links| links.hub())
    }

    fn overflow_trigger(&self) -> Option<Arc<crate::ws::OverflowTrigger>> {
        self.inner.mesh.overflow_trigger().get().cloned()
    }

    fn phones(&self) -> Option<Arc<crate::phones::Phones>> {
        self.inner.mesh.phones().get().cloned()
    }

    fn screen_relay(&self) -> Option<Arc<crate::screen::relay::TabRelay>> {
        Some(self.inner.screen.screen_relay().clone())
    }
    fn desktop_screen_supervisor(&self) -> Option<Arc<crate::screen::supervisor::Supervisor>> {
        Some(self.inner.screen.supervisor().clone())
    }

    fn fleet(&self) -> Option<Result<goat2_contracts::FleetSnapshot, String>> {
        self.fleet_snapshot()
    }

    fn offload_target_facts(
        &self,
        node_id: &str,
    ) -> Option<goat2_host_service::offload_fleet::OffloadTargetFacts> {
        self.offload_facts(node_id)
    }

    fn fleet_usage(&self) -> Option<Result<Vec<goat2_contracts::FleetMachineUsage>, String>> {
        self.fleet_usage_rows()
    }

    fn serves_fleet_usage(&self) -> bool {
        true
    }

    fn lan_connections_status(&self) -> Option<goat2_contracts::LanConnectionsStatus> {
        goat2_host_mesh::pen_lan::host_status(self.inner.mesh.lan(), &self.inner.settings.get())
    }

    fn watch_lan_connections(&self) -> Option<tokio::sync::watch::Receiver<u64>> {
        goat2_host_mesh::pen_lan::host_watch(self.inner.mesh.lan())
    }

    fn current_providers(&self) -> crate::providers::ProviderList {
        self.inner.providers.current()
    }

    fn stalled_ms_since(&self, since: std::time::Instant) -> u64 {
        self.inner.stall.stalled_ms_since(since)
    }

    fn terminals(&self) -> Option<Arc<crate::terminal::TerminalService>> {
        Some(self.inner.files.terminals().clone())
    }

    fn checkpoints(&self) -> Option<Arc<crate::checkpoint::CheckpointService>> {
        Some(self.inner.forge.checkpoints().clone())
    }
    fn board_peer_name(&self, owner: &ThreadId, thread: &ThreadId) -> Option<String> {
        let rd = self.inner.mesh.remote_dispatch();
        let s = rd.state.lock().unwrap_or_else(|p| p.into_inner());
        goat2_host_peer::rpc::board_peer_name(s.persisted.dispatched.values(), owner, thread)
    }
    fn board_partition(&self, thread: &ThreadId) -> Option<goat2_contracts::BoardTrustPartition> {
        Some(crate::bot::capabilities::board_partition(self, thread))
    }
    async fn begin_board_write(
        &self,
        board: &goat2_contracts::BoardId,
    ) -> Result<Option<Box<dyn Send + Sync>>, String> {
        let card = board
            .owner_thread_id()
            .and_then(|t| self.inner.store.card(&t));
        match card.and_then(|c| c.bot_id) {
            None => Ok(None),
            Some(_) => Ok(Some(Box::new(
                self.bot_runtime().begin_bot_write(self).await?,
            ))),
        }
    }
    fn board(&self) -> Option<Arc<goat2_host_ports::board::HostBoardRuntime>> {
        Some(self.inner.mcp.board().clone())
    }
    fn board_thread_held(&self, thread: &ThreadId) -> bool {
        crate::core::actor::board_wake::thread_held(self, thread)
    }
    async fn board_status(
        &self,
        board: &goat2_contracts::BoardId,
    ) -> goat2_host_ports::board::BoardServiceResult<goat2_contracts::BoardStatusResult> {
        self.inner.mcp.board().board_status(self, board).await
    }
    async fn board_wake(
        &self,
        input: goat2_contracts::BoardWakeInput,
    ) -> goat2_host_ports::board::BoardServiceResult<goat2_contracts::BoardWakeResult> {
        crate::core::actor::board_wake::operator_wake(self, input).await
    }
    fn card_runtime_busy(&self, card: &ThreadCard) -> bool {
        crate::worktree::restore::card_is_busy(self, card)
    }

    fn watch_usage(&self) -> Option<crate::api::UsageWatch> {
        Some(self.inner.usage_ledger.subscribe())
    }

    fn usage_has_scanned(&self) -> Option<bool> {
        Some(self.inner.usage_ledger.has_snapshot())
    }

    async fn query_usage(&self, refresh: bool) -> Option<goat2_contracts::UsageLedgerSnapshot> {
        Some(self.inner.usage_ledger.query(refresh).await)
    }

    fn pen_links(&self) -> Option<Arc<crate::pen_links::PenLinks>> {
        self.inner.mesh.pen_links_expect()
    }

    async fn diagnostics_snapshot(
        &self,
        opts: crate::diagnostics::HostDiagnosticsOptions,
    ) -> Option<crate::diagnostics::HostDiagnosticsSnapshot> {
        let diag = self.inner.diagnostics.as_ref()?;
        let status = crate::api::WsHost::host_status(self);
        let (pressure, disk, admission, folders_not_responding) = match status {
            Some(s) => (
                Some(s.pressure),
                Some(s.disk),
                Some(s.admission),
                s.folders_not_responding,
            ),
            None => (None, None, None, Vec::new()),
        };
        let mut snapshot = diag
            .collect_snapshot(opts, pressure, disk, admission, Some(&self.inner.stall))
            .await;
        snapshot.folders_not_responding = folders_not_responding;
        snapshot.memory_withdrawals = Some(self.memory_withdrawals());
        snapshot.mcp_servers = Some(self.mcp_telemetry_snapshot().await);
        snapshot.forge_quota = crate::diagnostics::forge_quota_diagnostics(
            &self.inner.forge.host().forge_quota_with_spend().await,
        );
        Some(snapshot)
    }

    async fn build_problem_report(
        &self,
        request: crate::diagnostics::ProblemReportRequest,
    ) -> Option<crate::diagnostics::ProblemReportBundle> {
        let mut literals = crate::diagnostics::PrivateLiterals::default();
        literals
            .paths
            .push(self.options().data_dir.to_string_lossy().into_owned());
        for key in ["HOME", "USERPROFILE"] {
            if let Ok(val) = std::env::var(key) {
                literals.paths.push(val);
            }
        }
        for key in ["USER", "USERNAME", "HOSTNAME"] {
            if let Ok(val) = std::env::var(key) {
                literals.identifiers.push(val);
            }
        }
        let diagnostics_val = if request.include_diagnostics {
            let snap = crate::api::WsHost::diagnostics_snapshot(
                self,
                crate::diagnostics::HostDiagnosticsOptions {
                    include_logs: true,
                    log_limit: 80,
                    min_log_level: None,
                    log_category: None,
                    rescan_strays: false,
                    rescan_storage: false,
                    probe_wsl: false,
                },
            )
            .await;
            if let Some(ref s) = snap {
                for fq in &s.forge_quota {
                    if let Some(ref acct) = fq.account {
                        literals.identifiers.push(acct.clone());
                    }
                }
            }
            snap.and_then(|s| serde_json::to_value(s).ok())
        } else {
            None
        };
        let (thread_outline, transcript_turns) = if let Some(ref raw_tid) = request.thread_id
            && (request.include_thread_outline || request.include_redacted_transcript)
        {
            let tid = ThreadId::new(raw_tid.trim());
            literals.identifiers.push(tid.as_str().to_owned());
            if let Some(card) = self.store().card(&tid) {
                if let Some(ref ws) = card.workspace {
                    if !ws.root.is_empty() {
                        literals.paths.push(ws.root.clone());
                    }
                    if let Some(ref wt) = ws.worktree_path {
                        literals.paths.push(wt.clone());
                    }
                }
                let last = self.store().last_seq(&tid).unwrap_or(0);
                // Strictly ONE bounded tail page (never read_after(thread, 0)).
                let lines = self
                    .store()
                    .read_page(&tid, last.saturating_add(1), 200)
                    .map(|(l, _)| l)
                    .unwrap_or_default();
                let (outline, turns) =
                    crate::diagnostics::extract_thread_report_data(card.kind.as_str(), &lines);
                (
                    request.include_thread_outline.then_some(outline),
                    if request.include_redacted_transcript {
                        turns
                    } else {
                        Vec::new()
                    },
                )
            } else {
                (None, Vec::new())
            }
        } else {
            (None, Vec::new())
        };
        Some(crate::diagnostics::build_problem_report(
            crate::diagnostics::ProblemReportInput {
                request,
                diagnostics: diagnostics_val,
                thread_outline,
                transcript_turns,
                private_literals: literals,
            },
        ))
    }

    fn redact_dynamic_secrets(&self, text: &str) -> String {
        self.approval_values().redact(text)
    }

    fn assets(&self) -> Option<Arc<crate::assets::AssetService>> {
        Some(self.inner.files.assets().clone())
    }

    fn uploads(&self) -> Option<Arc<crate::assets::uploads::AttachmentUploads>> {
        Some(self.inner.files.uploads().clone())
    }

    fn artifact_render(
        &self,
    ) -> Option<Arc<goat2_host_assets::artifact_render::ArtifactRenderService>> {
        self.inner.files.artifact_render().clone()
    }

    fn cards_caught_up(&self) {
        // The search backfill of an incomplete index waits for the first cards frame (owner
        // 2026-11-29); started once.
        if let Some(index) = self.search_index() {
            index.start_backfill(
                Arc::downgrade(self.store()),
                Arc::new(crate::search::LoadPressure),
            );
        }
    }
    fn watch_cursor(
        &self,
        thread_id: &ThreadId,
    ) -> (
        Vec<goat2_contracts::AgentCursorSnapshot>,
        tokio::sync::mpsc::UnboundedReceiver<goat2_contracts::AgentCursorSnapshot>,
    ) {
        self.inner.screen.cursor().subscribe(thread_id)
    }
    fn prompt_suggestion(&self, thread_id: &ThreadId) -> Option<goat2_contracts::PromptSuggestion> {
        Host::prompt_suggestion(self, thread_id)
    }
}
