//! Bot profiles, the bot runtime state, the inbox feed, the bot reconciliation pass lock, the Slack
//! runtime and scheduled tasks, held once as `Inner.bot` (PART_HOT W4 A7).

use super::*;

/// Bot state, held once as `Inner.bot` (PART_HOT W4 A7). The fields and their three locks
/// (`bots`, `reconcile_lock`, `slack`) are private to this module; the rest of the crate goes
/// through the accessors. The lock accessors hand back the guard (or the poisoned result) exactly
/// as `.lock()` did, so every caller keeps its guard scope and its poison handling.
pub(crate) struct BotState {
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
            scheduled_tasks,
            presence: Arc::new(goat2_host_kit::presence_registry::PresenceRegistry::new()),
        }
    }

    /// Locks the bot profiles; the caller handles a poisoned lock as it did on `.lock()`.
    pub(crate) fn lock_bots(
        &self,
    ) -> std::sync::LockResult<std::sync::MutexGuard<'_, Vec<BotProfile>>> {
        self.bots.lock()
    }

    /// The bots' runtime state.
    pub(crate) fn state(&self) -> &crate::bot::BotState {
        &self.state
    }

    /// The bot services.
    pub(crate) fn runtime(&self) -> &Arc<dyn crate::bot::runtime::BotRuntime> {
        &self.runtime
    }

    /// The open decision items every `subscribe_inbox` reads.
    pub(crate) fn inbox_feed(&self) -> &inbox_feed::InboxFeed {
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

    /// The scheduled task service.
    pub(crate) fn scheduled_tasks(&self) -> &Arc<crate::scheduled_tasks::ScheduledTaskService> {
        &self.scheduled_tasks
    }
}

impl Host {
    /// The bot services this host runs (goat2-host-bot, installed through
    /// [HostOptions::bot_runtime]).
    pub fn bot_runtime(&self) -> &Arc<dyn crate::bot::runtime::BotRuntime> {
        self.inner.bot.runtime()
    }

    /// The bot kernel's in-memory state (routes, attention, alerts, the inbox generation).
    pub fn bot_kernel(&self) -> &crate::bot::BotState {
        self.inner.bot.state()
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

    /// Remote thread dispatch over Pen 2.
    pub fn remote_dispatch_service(
        &self,
    ) -> &Arc<crate::mcp::remote_dispatch::RemoteDispatchService> {
        self.inner.mesh.remote_dispatch()
    }
}

/// Test hooks for the bot crate's tests that drive a whole host (goat2-host-bot
/// `bot::remote_dispatch_brain_tests`); each one calls the method or field it names, nothing more.
#[cfg(any(test, feature = "test-support"))]
impl Host {
    /// [Host::watch]: the live stream of a thread.
    pub fn test_watch(
        &self,
        id: &ThreadId,
    ) -> (
        broadcast::Receiver<crate::api::ThreadLive>,
        Vec<crate::api::StreamingItem>,
    ) {
        self.watch(id)
    }

    /// [Host::promote_inflight_waits].
    pub fn test_promote_inflight_waits(
        &self,
        caller: &ThreadId,
        run: &goat2_contracts::RunId,
        input_id: goat2_contracts::InputId,
    ) -> usize {
        self.promote_inflight_waits(caller, run, input_id)
    }

    /// Publishes a default runtime for `thread`, changed by `set`.
    pub fn test_set_runtime(&self, thread: ThreadId, set: impl FnOnce(&mut Runtime)) {
        let mut runtime = Runtime::default();
        set(&mut runtime);
        self.inner
            .runtime
            .lock()
            .expect("runtime")
            .insert(thread, runtime);
    }
}
