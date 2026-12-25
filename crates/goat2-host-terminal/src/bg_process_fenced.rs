//! Starting a background process behind the Vault fence. The files the command runs decide, whoever asked for it.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use goat2_contracts::ThreadId;
use goat2_engine_api::vault_fence::{FenceRequest, FencedCommand};
use goat2_host_kit::fenced_start::log_refusal;
use tokio::sync::Notify;

use super::{BgProcessError, BgProcessManager, child_env, lock_or_recover};

/// A start that waits for the launcher. It is no process of its thread yet, so a stop of the thread has to reach it here.
pub(super) struct Starting {
    thread_id: ThreadId,
    stopped: AtomicBool,
    stop: Notify,
}

impl Starting {
    fn stop(&self) {
        self.stopped.store(true, Ordering::SeqCst);
        self.stop.notify_one();
    }

    /// Asked under the lock of the registry, where the process is entered.
    pub(super) fn is_stopped(&self) -> bool {
        self.stopped.load(Ordering::SeqCst)
    }
}

/// Takes the start off the list again.
pub(super) struct StartingGuard<'a> {
    manager: &'a BgProcessManager,
    pub(super) starting: Arc<Starting>,
}

impl Drop for StartingGuard<'_> {
    fn drop(&mut self) {
        lock_or_recover(&self.manager.starting).retain(|other| !Arc::ptr_eq(other, &self.starting));
    }
}

pub(super) fn stopped_while_starting() -> BgProcessError {
    BgProcessError::new(
        "spawn_failed",
        "the thread was stopped while the process was starting",
    )
}

impl BgProcessManager {
    pub(super) fn begin_start(&self, thread_id: &ThreadId) -> StartingGuard<'_> {
        let starting = Arc::new(Starting {
            thread_id: thread_id.clone(),
            stopped: AtomicBool::new(false),
            stop: Notify::new(),
        });
        lock_or_recover(&self.starting).push(starting.clone());
        StartingGuard {
            manager: self,
            starting,
        }
    }

    /// Stop what waits for the launcher, of one thread or of all.
    pub(super) fn stop_starting(&self, thread_id: Option<&ThreadId>) {
        for starting in lock_or_recover(&self.starting).iter() {
            if thread_id.is_none_or(|id| *id == starting.thread_id) {
                starting.stop();
            }
        }
    }
}

/// The running shell. Until then every way out ends the launcher.
pub(super) async fn spawn(
    request: FenceRequest,
    command: &str,
    cwd: &Path,
    starting: &Starting,
) -> Result<tokio::process::Child, BgProcessError> {
    let mut fenced = FencedCommand::new(request, "/bin/sh").args(["-c", command]);
    let std = fenced.as_std_mut();
    std.current_dir(cwd).env_clear().envs(child_env());
    // Clearing took away the removal of these.
    goat2_engine_api::process::scrub_host_runtime_env(std);
    let failed = |error: std::io::Error| {
        log_refusal("process.run", &error);
        BgProcessError::new("spawn_failed", format!("failed to spawn process: {error}"))
    };
    let launcher = fenced.spawn().map_err(failed)?;
    tokio::select! {
        biased;
        () = starting.stop.notified() => Err(stopped_while_starting()),
        child = launcher.confirm() => child.map_err(failed),
    }
}

#[cfg(all(test, unix))]
#[path = "bg_process_fenced_tests.rs"]
mod tests;
