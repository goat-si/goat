//! Proactive Bot Activity Memory, Morning Briefings, Contextual Nudges, and Draft Replies.

#[cfg(any(test, feature = "test-support"))]
pub mod channel_fakes;
pub(crate) mod channels;
pub mod chat_tool;
pub mod checkpoint;
pub(crate) mod continuity;
pub(crate) mod discovery;
pub mod drafts;
pub mod engine;
#[cfg(test)]
mod engine_tests;
pub mod harvester;
pub(crate) mod hub_copy;
pub mod memory_sync;
pub(crate) mod migrate;
mod run_words;
pub mod scheduler;
pub(crate) mod silence;
pub mod stewardship;
#[cfg(test)]
mod stewardship_tests;
pub mod store;
pub(crate) mod synthesis;
#[cfg(test)]
mod tests;
mod unanswered;
#[cfg(test)]
mod unanswered_tests;
mod watch_args;
mod watches;
mod web_text;
mod web_watch;

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use goat2_contracts::{ProactiveAction, ProactiveBotSettings, ProactiveStatusSnapshot, ThreadId};
use goat2_host_core::core::Host;
use tokio::sync::Notify;

use crate::api::CommandReply;
use crate::bot::HostBots;

/// Runtime handles held inside `goat2_host_bot::BotState` (0 new `Inner` fields or locks).
#[derive(Debug, Default)]
pub struct ProactiveState {
    pub(crate) wake: Arc<Notify>,
    pub(crate) run_lock: Arc<tokio::sync::Mutex<()>>,
    /// Held for a whole cycle, model call included. Taken before [Self::run_lock].
    pub(crate) cycle_lock: Arc<tokio::sync::Mutex<()>>,
    store: Mutex<Option<store::ProactiveStore>>,
    status: Mutex<Option<Arc<ProactiveStatusSnapshot>>>,
    /// The last log line each bot session was given proactive messages up to.
    seen: Mutex<HashMap<ThreadId, u64>>,
    copied: Mutex<Option<ProactiveBotSettings>>,
    /// The channels the activity log last described.
    logged: Mutex<Option<channels::Logged>>,
    pub(crate) platforms: channels::PlatformsSlot,
    /// Set only by tests, which read from a server on this machine.
    web_guard: std::sync::OnceLock<goat2_host_gateway::gateway::outbound_webhooks::NetGuard>,
    pub(crate) shutdown: Arc<AtomicBool>,
    pub(crate) task: Mutex<Option<tokio::task::JoinHandle<()>>>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl ProactiveState {
    /// The host's one store, created on first use. The loop asks only while proactive is on.
    pub(crate) fn store(&self, host: &Host) -> Result<store::ProactiveStore, String> {
        let mut held = lock(&self.store);
        if let Some(store) = &*held {
            return Ok(store.clone());
        }
        let store = store::ProactiveStore::open(&host.options().data_dir)?;
        *held = Some(store.clone());
        Ok(store)
    }

    /// Which addresses a watched page may be read from: public https ones.
    fn web_guard(&self) -> goat2_host_gateway::gateway::outbound_webhooks::NetGuard {
        use goat2_host_gateway::gateway::outbound_webhooks::NetGuard;
        *self.web_guard.get_or_init(NetGuard::strict)
    }

    pub(crate) fn opened(&self) -> Option<store::ProactiveStore> {
        lock(&self.store).clone()
    }

    /// Records the settings the Hub's copy is about to hold. False when it holds them already.
    pub(crate) fn note_copied(&self, settings: &ProactiveBotSettings) -> bool {
        let mut copied = lock(&self.copied);
        let changed = copied.as_ref() != Some(settings);
        *copied = Some(settings.clone());
        changed
    }

    pub(crate) fn seen(&self, thread: &ThreadId) -> Option<u64> {
        lock(&self.seen).get(thread).copied()
    }

    pub(crate) fn set_seen(&self, thread: &ThreadId, seq: u64) {
        lock(&self.seen).insert(thread.clone(), seq);
    }

    fn remember(&self, status: &Arc<ProactiveStatusSnapshot>) {
        *lock(&self.status) = Some(Arc::clone(status));
    }

    /// The last status sent to clients, from memory: a client that connects reads no database.
    pub(crate) fn last_status(&self) -> Option<Arc<ProactiveStatusSnapshot>> {
        lock(&self.status).clone()
    }
}

/// Moves an install that never touched proactive to the new default, once ([migrate]).
pub fn migrate_defaults(host: &Host) {
    let mut bots: Vec<String> = crate::api::WsHost::bots(host)
        .iter()
        .map(|b| b.bot_id.to_string())
        .collect();
    bots.push("goat".into());
    match migrate::run(&host.options().data_dir, host.settings_store(), &bots) {
        Ok(outcome) => tracing::debug!(?outcome, "proactive default checked"),
        Err(error) => tracing::warn!(%error, "proactive default not moved"),
    }
}

/// Starts the 0-Hz-idle proactive background coordinator on host startup.
pub fn start(host: &Host) {
    let state = &host.bot_services().proactive;
    state.shutdown.store(false, Ordering::Release);
    let mut guard = state
        .task
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if guard.is_some() {
        return;
    }
    let host_clone = host.clone();
    let handle = tokio::spawn(async move {
        engine::run_background_loop(host_clone).await;
    });
    *guard = Some(handle);
}

/// Stops the proactive background coordinator cleanly on host shutdown.
pub fn shutdown(host: &Host) {
    let state = &host.bot_services().proactive;
    state.shutdown.store(true, Ordering::Release);
    state.wake.notify_waiters();
    if let Some(handle) = state
        .task
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take()
    {
        handle.abort();
        // Abort drops the Host clone only once the runtime polls the task. This runs off the
        // runtime (host shutdown uses spawn_blocking), so wait until that drop happens.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while !handle.is_finished() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }
}

/// Dispatches an authenticated owner `ClientFrame::ProactiveAction`.
pub async fn handle_action(host: &Host, action: ProactiveAction) -> CommandReply {
    engine::handle_action(host, action).await
}
