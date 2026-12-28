//! What the `providers` module needs from the running host (PART_HOT_W2 W2-engines), and the
//! sign-in links the host keeps for it. The facade's `Host` implements [ProvidersHost]
//! (`goat2-host/src/core/providers_host.rs`).

use std::sync::Arc;

use goat2_contracts::{RequestId, ThreadId};
use goat2_host_store::ThreadStore;

use crate::providers::Providers;

/// The link an engine asked the person to open to sign in (`EngineEvent::AuthRequired.url`), kept
/// for as long as its `signin` request is open. Memory only: such links often carry one-time
/// codes in their query, so they never go into the thread log, whose `request.opened` keeps a
/// bounded summary without them. The providers module hands the link to the UI as
/// `ServerProviderAuth.action` (`goat2_contracts::AcpRegistryUrlAuthAction`).
#[derive(Clone, PartialEq, Eq)]
pub struct SigninLink {
    pub thread_id: ThreadId,
    pub request_id: RequestId,
    pub url: String,
    pub message: String,
}

impl std::fmt::Debug for SigninLink {
    // The URL stays out of logs and panic messages.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SigninLink")
            .field("thread_id", &self.thread_id)
            .field("request_id", &self.request_id)
            .field("url", &"<redacted>")
            .finish_non_exhaustive()
    }
}

/// Auth-transition control mode for live thread actors bound to a provider instance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthStopMode {
    /// Hold turn admission and stop all active/idle sessions without altering user queue holds.
    Hold,
    /// Release the auth-transition hold and wake queued work whose thread is not user-held.
    Release,
    /// Stop all active/idle sessions without altering user queue holds, then resume eligible work.
    Recycle,
}

/// Outcome of stopping live engine sessions bound to a provider instance during an auth transition.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AuthSessionStopReport {
    pub stopped: usize,
    pub timed_out: usize,
}

/// The host as `Providers` sees it: every non-test use `providers/mod.rs` made of `Host`.
#[async_trait::async_trait]
pub trait ProvidersHost: Send + Sync {
    /// Register a spawned task, so the host aborts it on shutdown.
    fn track(&self, task: &tokio::task::JoinHandle<()>);
    /// Re-send a thread's card with its UI fields served again.
    fn publish_refreshed(&self, id: &ThreadId) -> bool;
    /// The sign-in links of open `signin` requests, oldest first.
    fn signin_links(&self) -> Vec<SigninLink>;
    /// The thread store.
    fn store(&self) -> &Arc<dyn ThreadStore>;
    /// The host's own providers.
    fn providers(&self) -> &Providers;
    /// Why the sandbox probe keeps Code Mode off, if it does.
    fn sandbox_gate_reason(&self) -> Option<String>;
    /// Whether this host offers Plan interaction mode at all (`HostOptions::plan_mode_enabled`).
    fn plan_mode_enabled(&self) -> bool;
    /// The skills a thread on `driver` can name with `$` in `cwd` (the host's skill roots
    /// and settings). An ACP registry agent's driver is acpRegistry:<agentId>.
    async fn host_skills(
        &self,
        driver: &str,
        cwd: Option<&str>,
    ) -> Vec<goat2_contracts::ServerProviderSkill>;
    /// The home folder whose harness folders are read. None: no person's files are.
    fn skills_home_dir(&self) -> Option<std::path::PathBuf> {
        None
    }
    /// Apply an auth-transition action (`Hold`, `Release`, or `Recycle`) to sessions bound to
    /// `instance_id`.
    async fn auth_transition_sessions(
        &self,
        _instance_id: &str,
        _mode: AuthStopMode,
    ) -> AuthSessionStopReport {
        AuthSessionStopReport::default()
    }
    /// Recycle idle engine sessions bound to `instance_id` whose `program_status()` is `Stale`.
    async fn restart_stale_sessions(&self, _instance_id: &str) -> usize {
        0
    }
    /// A handle on the same host for a spawned task.
    fn clone_host(&self) -> Arc<dyn ProvidersHost>;
}
