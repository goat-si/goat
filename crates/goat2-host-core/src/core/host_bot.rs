//! Bot profiles, the bot runtime state, the inbox feed, the bot reconciliation pass lock, the Slack
//! runtime and scheduled tasks, held once as `Inner.bot` (PART_HOT W4 A7).

use super::*;

/// Bot state, held once as `Inner.bot` (PART_HOT W4 A7). The fields and their three locks
/// (`bots`, `reconcile_lock`, `slack`) are private to this module; the rest of the crate goes
/// through the accessors. The lock accessors hand back the guard (or the poisoned result) exactly
/// as `.lock()` did, so every caller keeps its guard scope and its poison handling.
pub struct BotState {
    bots: Mutex<Vec<BotProfile>>,
    /// The bots' runtime state: waits, guards, routes, attention, alerts, the work ledger and the
    /// Pool brain ([crate::bot::BotState]).
    state: crate::bot::BotState,
    /// The bot services (goat2-host-bot) through their seam ([crate::bot::runtime]).
    runtime: Arc<dyn crate::bot::runtime::BotRuntime>,
    /// The open decision items every `subscribe_inbox` reads ([inbox_feed]).
    inbox_feed: inbox_feed::InboxFeed,
    /// One bot reconciliation pass at a time (see [crate::bot::models]).
    reconcile_lock: tokio::sync::Mutex<()>,
    /// Slack channel runtime (S4a, `crate::channels::slack_runtime`), opened at host start; None
    /// before start or when its state could not open.
    slack: Mutex<Option<Arc<crate::channels::slack_runtime::SlackRuntime>>>,
    /// Unified multi-platform bot channels manager (Slack, Discord, Telegram), opened at host start.
    bot_channels: Mutex<Option<Arc<goat2_host_channels::unified_manager::UnifiedBotChannelsManager>>>,
    /// Persistent scheduled tasks (interval, fixed_time, webhook) and background ticker.
    scheduled_tasks: Arc<crate::scheduled_tasks::ScheduledTaskService>,
    /// Multi-client surface presence registry (WS UI & paired phones; 0 new Inner fields).
    presence: Arc<goat2_host_kit::presence_registry::PresenceRegistry>,
}

impl BotState {
    /// Built where `Host::open` built these fields, with the same expressions: `scheduled_tasks`
    /// is the service `Host::open` opened before it built `Inner`.
    pub(super) fn new(
        bot_model_policy: bool,
        scheduled_tasks: Arc<crate::scheduled_tasks::ScheduledTaskService>,
        runtime: Arc<dyn crate::bot::runtime::BotRuntime>,
    ) -> Self {
        Self {
            bots: Mutex::new(Vec::new()),
            state: crate::bot::BotState::with_model_policy(bot_model_policy),
            runtime,
            inbox_feed: inbox_feed::InboxFeed::default(),
            reconcile_lock: tokio::sync::Mutex::new(()),
            slack: Mutex::new(None),
            bot_channels: Mutex::new(None),
            scheduled_tasks,
            presence: Arc::new(goat2_host_kit::presence_registry::PresenceRegistry::new()),
        }
    }

    /// Locks the bot profiles; the caller handles a poisoned lock as it did on `.lock()`.
    pub fn lock_bots(&self) -> std::sync::LockResult<std::sync::MutexGuard<'_, Vec<BotProfile>>> {
        self.bots.lock()
    }

    /// The bots' runtime state.
    pub fn state(&self) -> &crate::bot::BotState {
        &self.state
    }

    /// The bot services.
    pub(crate) fn runtime(&self) -> &Arc<dyn crate::bot::runtime::BotRuntime> {
        &self.runtime
    }

    /// The open decision items every `subscribe_inbox` reads.
    pub fn inbox_feed(&self) -> &inbox_feed::InboxFeed {
        &self.inbox_feed
    }

    /// Multi-client presence registry for connected desktop/web/mobile surfaces.
    pub(crate) fn presence(&self) -> &Arc<goat2_host_kit::presence_registry::PresenceRegistry> {
        &self.presence
    }

    /// Waits for the bot reconciliation pass lock; the pass runs while the guard is held.
    pub(crate) async fn reconcile_pass(&self) -> tokio::sync::MutexGuard<'_, ()> {
        self.reconcile_lock.lock().await
    }

    /// Locks the Slack runtime slot; the caller handles a poisoned lock as it did on `.lock()`.
    pub(crate) fn lock_slack(
        &self,
    ) -> std::sync::LockResult<
        std::sync::MutexGuard<'_, Option<Arc<crate::channels::slack_runtime::SlackRuntime>>>,
    > {
        self.slack.lock()
    }

    pub(crate) fn lock_bot_channels(&self) -> std::sync::MutexGuard<'_, Option<Arc<goat2_host_channels::unified_manager::UnifiedBotChannelsManager>>> {
        self.bot_channels.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// The scheduled task service.
    pub fn scheduled_tasks(&self) -> &Arc<crate::scheduled_tasks::ScheduledTaskService> {
        &self.scheduled_tasks
    }
}

impl Host {
    /// The bot services this host runs (goat2-host-bot, installed through
    /// [HostOptions::bot_runtime]).
    pub fn bot_runtime(&self) -> &Arc<dyn crate::bot::runtime::BotRuntime> {
        self.inner.bot.runtime()
    }
}

/// Host state the bot services (goat2-host-bot) read. Each accessor returns or reads the field it
/// names, nothing more, so every [Inner] field stays `pub(crate)`.
impl Host {
    /// The card updates sender (`subscribe` for the card stream, `send` to publish).
    pub fn cards_tx(&self) -> &broadcast::Sender<CardUpdate> {
        &self.inner.cards_tx
    }

    /// The provider instances and their catalogs.
    pub fn providers_service(&self) -> &Arc<crate::providers::Providers> {
        &self.inner.providers
    }

    /// The memory service.
    pub fn memory_service(&self) -> &Arc<crate::memory::MemoryService> {
        self.inner.secrets.memory()
    }

    /// The secret answers a person approved.
    pub fn approval_values(&self) -> &Arc<crate::secrets::approval_values::ApprovalValues> {
        self.inner.secrets.approval_values()
    }

    /// How many pull request watch cards the thread has.
    pub fn pr_watch_count(&self, thread: &ThreadId) -> usize {
        self.inner
            .forge
            .lock_pr_watch_cache()
            .expect("pr watch cache")
            .get(thread)
            .map_or(0, Vec::len)
    }

    /// The slot of this host's embedded control plane (empty until installed).
    pub fn control_plane_slot(&self) -> &OnceLock<Arc<crate::control_plane::ControlPlaneHandle>> {
        self.inner.mesh.control_plane()
    }

    pub fn bot_channels(&self) -> Option<Arc<goat2_host_channels::unified_manager::UnifiedBotChannelsManager>> {
        self.inner.bot.lock_bot_channels().clone()
    }
    pub(crate) fn start_bot_channels(&self) {
        let Some(rt) = crate::channels::slack_runtime::runtime(self) else { return; };
        match goat2_host_channels::unified_manager::UnifiedBotChannelsManager::open(self.inner.opts.data_dir.clone(), rt.manager().clone()) {
            Ok(mgr) => { mgr.start(); self.inner.bot.lock_bot_channels().replace(Arc::new(mgr)); }
            Err(err) => tracing::warn!(%err, "unified bot channels did not open"),
        }
    }
    pub(crate) async fn shutdown_bot_channels(&self) {
        let taken = self.inner.bot.lock_bot_channels().take();
        if let Some(mgr) = taken { mgr.shutdown().await; }
    }
    pub(crate) async fn pause_for_channel_unlink(&self) -> Result<tokio::sync::OwnedRwLockWriteGuard<()>, crate::api::CommandError> {
        let fence = self.inner.secrets.memory().send_fence_pause().await
            .ok_or_else(|| crate::api::command_error(crate::api::Reason::NotAvailable, "a policy-protected send is still in progress"))?;
        self.inner.secrets.memory().invalidate_capability_policy().map_err(|e| crate::api::command_error(crate::api::Reason::Internal, e))?;
        Ok(fence)
    }
    fn bot_channel_ctx(&self) -> goat2_host_channels::unified_manager::ChannelOpContext {
        let base = self.inner.mcp.mcp_url().get().map(|u| u.trim().trim_end_matches('/').strip_suffix("/mcp").unwrap_or(u.trim().trim_end_matches('/')).to_owned());
        goat2_host_channels::unified_manager::ChannelOpContext {
            local_host_base_url: base,
            holder_machine_id: crate::channels::slack_runtime::runtime(self).map(|r| r.holder().to_owned()),
            slack_bridge: Some(Arc::new(crate::channels::slack_runtime::HostSlackBridge(self.clone()))),
            ..Default::default()
        }
    }
    pub(crate) async fn handle_bot_channel_command(&self, request: goat2_contracts::BotChannelOp) -> crate::api::CommandReply {
        use goat2_host_channels::unified_manager::UnifiedChannelError as E;
        let Some(mgr) = self.bot_channels() else {
            return Err(crate::api::command_error(crate::api::Reason::NotAvailable, "multi-platform bot channel runtime is not initialized"));
        };
        let is_unlink = matches!(request, goat2_contracts::BotChannelOp::UnlinkUser { .. });
        let _fence = if is_unlink { Some(self.pause_for_channel_unlink().await?) } else { None };
        let res = mgr.handle_op(request, self.bot_channel_ctx()).await.map_err(|err| {
            let r = match err {
                E::InvalidRequest(_) | E::InvalidState => crate::api::Reason::InvalidRequest,
                E::NotFound(_) | E::NotAvailable(_) | E::Upstream(_) => crate::api::Reason::NotAvailable,
                E::NotAllowed(_) => crate::api::Reason::NotAllowed,
                E::Internal(_) => crate::api::Reason::Internal,
            };
            crate::api::command_error(r, err.to_string())
        })?;
        if is_unlink { self.withdraw_live_memory(None); }
        Ok(crate::api::CommandValue { bot_channel: Some(Box::new(res)), ..crate::api::CommandValue::default() })
    }
}

#[async_trait::async_trait]
impl goat2_host_ports::api::ChannelOAuthCallbackApi for Host {
    fn bot_channels_enabled(&self) -> bool { Host::bot_channels_enabled(self) }
    async fn complete_loopback_callback(&self, q: goat2_host_ports::api::ChannelOAuthCallbackQuery) -> Result<String, goat2_host_ports::api::ChannelOAuthCallbackError> {
        use goat2_host_channels::unified_manager::UnifiedChannelError as E;
        use goat2_host_ports::api::ChannelOAuthCallbackError as Out;
        if !self.bot_channels_enabled() { return Err(Out::Disabled); }
        let mgr = self.bot_channels().ok_or_else(|| Out::Upstream("bot channels runtime unavailable".into()))?;
        mgr.complete_loopback_callback(q.state.as_deref(), q.handoff.as_deref(), q.platform.as_deref(), self.bot_channel_ctx())
            .await.map_err(|e| match e { E::InvalidState => Out::InvalidState, E::InvalidRequest(m) => Out::InvalidRequest(m), o => Out::Upstream(o.to_string()) })
    }
}
