//! Proactive Bot Activity Memory, Morning Briefings, Contextual Nudges, and Draft Replies.

pub mod checkpoint;
pub mod drafts;
pub mod engine;
pub mod harvester;
pub mod memory_sync;
pub(crate) mod migrate;
pub mod scheduler;
pub(crate) mod silence;
pub mod store;
#[cfg(test)]
mod tests;
mod unanswered;
#[cfg(test)]
mod unanswered_tests;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use goat2_contracts::ProactiveAction;
use goat2_host_core::core::Host;
use tokio::sync::Notify;

use crate::api::CommandReply;
use crate::bot::HostBots;

/// Runtime handles held inside `goat2_host_bot::BotState` (0 new `Inner` fields or locks).
#[derive(Debug, Default)]
pub struct ProactiveState {
    pub(crate) wake: Arc<Notify>,
    pub(crate) run_lock: Arc<tokio::sync::Mutex<()>>,
    pub(crate) shutdown: Arc<AtomicBool>,
    pub(crate) task: Mutex<Option<tokio::task::JoinHandle<()>>>,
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
