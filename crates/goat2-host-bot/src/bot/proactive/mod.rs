//! Proactive Bot Activity Memory, Morning Briefings, Contextual Nudges, and Draft Replies.

pub mod checkpoint;
pub mod drafts;
pub mod engine;
pub mod harvester;
pub mod memory_sync;
pub mod scheduler;
pub mod store;
#[cfg(test)]
mod tests;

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
    }
}

/// Dispatches an authenticated owner `ClientFrame::ProactiveAction`.
pub async fn handle_action(host: &Host, action: ProactiveAction) -> CommandReply {
    engine::handle_action(host, action).await
}
