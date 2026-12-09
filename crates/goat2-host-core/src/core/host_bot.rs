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
    ) -> Self {
        Self {
            bots: Mutex::new(Vec::new()),
            state: crate::bot::BotState::with_model_policy(bot_model_policy),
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
