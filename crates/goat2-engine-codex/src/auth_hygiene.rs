//! Gateway OAuth login tracking, grant-scoped HTTP retry / WebSocket reuse invalidation on
//! `account/logout` (while preserving connections on same-grant token refresh), and secret-safe
//! command-based provider auth execution (`stderr` redirected to `/dev/null`).

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::path::Path;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use goat2_engine_api::process::{GroupGuard, scrub_host_runtime_env};
use goat2_engine_api::spawn_guard::{NoConsoleWindow, spawn_locked};
use tokio::io::AsyncReadExt;
use tokio::process::Command;
use tokio::sync::watch;

/// Maximum stdout bytes accepted from a command-based provider auth script.
const MAX_AUTH_COMMAND_STDOUT_BYTES: u64 = 64 * 1024;

/// Failure returned by [run_provider_auth_command]. Never embeds child stderr so failing auth
/// scripts cannot leak secrets into error messages or diagnostics.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AuthCommandError {
    #[error("provider auth command failed to spawn: {0}")]
    Spawn(String),
    #[error("provider auth command timed out")]
    TimedOut,
    #[error("provider auth command exited with status {code:?} (stderr discarded)")]
    NonZeroExit { code: Option<i32> },
    #[error("provider auth command produced empty stdout")]
    EmptyOutput,
    #[error("provider auth command output was not valid UTF-8")]
    InvalidUtf8,
}

/// Run a command-based provider auth helper with `stderr` redirected to `/dev/null` (`Stdio::null`)
/// so failing scripts never leak secrets into errors, logs, or diagnostics.
pub async fn run_provider_auth_command(
    program: &Path,
    args: &[OsString],
    env_set: &[(OsString, OsString)],
    cwd: Option<&Path>,
    timeout: Duration,
) -> Result<String, AuthCommandError> {
    goat2_engine_api::vault_fence::refuse_unasked()
        .map_err(|e| AuthCommandError::Spawn(e.kind().to_string()))?;
    let mut cmd = Command::new(program);
    cmd.args(args);
    scrub_host_runtime_env(cmd.as_std_mut());
    cmd.no_console_window();
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    for (k, v) in env_set {
        cmd.env(k, v);
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    #[cfg(unix)]
    cmd.process_group(0);

    let mut child =
        spawn_locked(|| cmd.spawn()).map_err(|e| AuthCommandError::Spawn(e.kind().to_string()))?;
    let _group = GroupGuard::new(child.id());
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| AuthCommandError::Spawn("stdout unavailable".into()))?;

    let work = async {
        let mut buf = Vec::new();
        let _ = stdout
            .take(MAX_AUTH_COMMAND_STDOUT_BYTES)
            .read_to_end(&mut buf)
            .await;
        let status = child
            .wait()
            .await
            .map_err(|e| AuthCommandError::Spawn(e.kind().to_string()))?;
        if !status.success() {
            return Err(AuthCommandError::NonZeroExit {
                code: status.code(),
            });
        }
        let text = String::from_utf8(buf).map_err(|_| AuthCommandError::InvalidUtf8)?;
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return Err(AuthCommandError::EmptyOutput);
        }
        Ok(trimmed.to_owned())
    };

    match tokio::time::timeout(timeout, work).await {
        Ok(result) => result,
        Err(_) => {
            let _ = child.start_kill();
            Err(AuthCommandError::TimedOut)
        }
    }
}

/// Summary of what [GrantCoordinator::on_logout] cancelled and revoked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogoutRevocation {
    pub new_epoch: u64,
    pub cancelled_gateway_logins: Vec<String>,
}

/// Connection / retry lease bound to a specific auth grant epoch for one provider instance.
#[derive(Debug, Clone)]
pub struct GrantBinding {
    instance_id: String,
    bound_epoch: u64,
    revocation_rx: watch::Receiver<u64>,
}

impl GrantBinding {
    /// Epoch this binding was issued under.
    pub fn bound_epoch(&self) -> u64 {
        self.bound_epoch
    }

    /// True while the bound grant has not been revoked by `account/logout` or a grant switch.
    /// Same-grant token refreshes keep this `true`.
    pub fn is_valid(&self) -> bool {
        *self.revocation_rx.borrow() == self.bound_epoch
    }

    /// Whether a queued HTTP retry bound to this grant may proceed.
    pub fn can_retry_http(&self) -> bool {
        self.is_valid()
    }

    /// Whether a pooled/persistent WebSocket connection bound to this grant may be reused.
    pub fn can_reuse_ws(&self) -> bool {
        self.is_valid()
    }

    /// Instance identifier this lease belongs to.
    pub fn instance_id(&self) -> &str {
        &self.instance_id
    }

    /// Resolves as soon as this grant is revoked.
    pub async fn wait_revoked(&mut self) {
        let bound = self.bound_epoch;
        let _ = self.revocation_rx.wait_for(|&epoch| epoch != bound).await;
    }
}

struct InstanceGrantState {
    active_grant_id: Option<String>,
    revocation_epoch: u64,
    token_refresh_count: u64,
    pending_gateway_logins: HashSet<String>,
    revocation_tx: watch::Sender<u64>,
}

impl Default for InstanceGrantState {
    fn default() -> Self {
        let (revocation_tx, _) = watch::channel(0);
        Self {
            active_grant_id: None,
            revocation_epoch: 0,
            token_refresh_count: 0,
            pending_gateway_logins: HashSet::new(),
            revocation_tx,
        }
    }
}

/// Tracks active grants, pending gateway OAuth logins, and revocation epochs per provider instance.
#[derive(Default)]
pub struct GrantCoordinator {
    instances: Mutex<HashMap<String, InstanceGrantState>>,
}

impl GrantCoordinator {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, InstanceGrantState>> {
        self.instances
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Issue a grant binding for queued HTTP retries or reusable WebSocket connections.
    pub fn bind(&self, instance_id: &str) -> GrantBinding {
        let mut map = self.lock();
        let state = map.entry(instance_id.to_owned()).or_default();
        GrantBinding {
            instance_id: instance_id.to_owned(),
            bound_epoch: state.revocation_epoch,
            revocation_rx: state.revocation_tx.subscribe(),
        }
    }

    /// Record a pending gateway OAuth sign-in so `account/logout` can cancel it.
    pub fn register_gateway_login(&self, instance_id: &str, login_id: impl Into<String>) {
        let mut map = self.lock();
        let state = map.entry(instance_id.to_owned()).or_default();
        state.pending_gateway_logins.insert(login_id.into());
    }

    /// Clear a finished or cancelled gateway OAuth sign-in (`None` clears all pending logins).
    pub fn finish_gateway_login(&self, instance_id: &str, login_id: Option<&str>) {
        let mut map = self.lock();
        if let Some(state) = map.get_mut(instance_id) {
            match login_id {
                Some(id) => {
                    state.pending_gateway_logins.remove(id);
                }
                None => state.pending_gateway_logins.clear(),
            }
        }
    }

    /// Whether any gateway OAuth login is currently pending for `instance_id`.
    pub fn has_pending_gateway_login(&self, instance_id: &str) -> bool {
        self.lock()
            .get(instance_id)
            .is_some_and(|s| !s.pending_gateway_logins.is_empty())
    }

    /// Record a token refresh. When the grant identity is unchanged (same-grant token refresh),
    /// `revocation_epoch` stays intact so live WS connections and queued HTTP retries are
    /// preserved. If the grant identity changed to a different account, the previous grant's
    /// epoch is revoked.
    pub fn on_token_refresh(&self, instance_id: &str, grant_id: Option<&str>) -> u64 {
        let mut map = self.lock();
        let state = map.entry(instance_id.to_owned()).or_default();
        let normalized = grant_id
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_ascii_lowercase);
        let switched_grant = match (&state.active_grant_id, &normalized) {
            (Some(current), Some(next)) => current != next,
            _ => false,
        };
        if let Some(next) = normalized {
            state.active_grant_id = Some(next);
        }
        state.token_refresh_count = state.token_refresh_count.saturating_add(1);
        if switched_grant {
            state.revocation_epoch = state.revocation_epoch.saturating_add(1);
            state.revocation_tx.send_replace(state.revocation_epoch);
        }
        state.revocation_epoch
    }

    /// Handle `account/logout`: cancel all pending gateway sign-ins and bump `revocation_epoch`
    /// so every queued HTTP retry and WS connection bound to the revoked grant is invalidated.
    pub fn on_logout(&self, instance_id: &str) -> LogoutRevocation {
        let mut map = self.lock();
        let state = map.entry(instance_id.to_owned()).or_default();
        let mut cancelled: Vec<String> = state.pending_gateway_logins.drain().collect();
        cancelled.sort();
        state.active_grant_id = None;
        state.revocation_epoch = state.revocation_epoch.saturating_add(1);
        state.revocation_tx.send_replace(state.revocation_epoch);
        LogoutRevocation {
            new_epoch: state.revocation_epoch,
            cancelled_gateway_logins: cancelled,
        }
    }

    /// Number of token refreshes observed on `instance_id`.
    pub fn token_refresh_count(&self, instance_id: &str) -> u64 {
        self.lock()
            .get(instance_id)
            .map(|s| s.token_refresh_count)
            .unwrap_or(0)
    }

    /// Current revocation epoch for `instance_id`.
    pub fn revocation_epoch(&self, instance_id: &str) -> u64 {
        self.lock()
            .get(instance_id)
            .map(|s| s.revocation_epoch)
            .unwrap_or(0)
    }
}

/// Shared handle to [GrantCoordinator].
pub type SharedGrantCoordinator = Arc<GrantCoordinator>;

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn grant_coordinator_preserves_same_grant_refresh_and_revokes_on_logout() {
        let grants = Arc::new(GrantCoordinator::default());
        grants.on_token_refresh("codex", Some("acct-a"));
        let mut binding = grants.bind("codex");
        grants.register_gateway_login("codex", "gw-login-1");

        grants.on_token_refresh("codex", Some("acct-a"));
        assert!(binding.can_retry_http());
        assert!(binding.can_reuse_ws());
        assert!(grants.has_pending_gateway_login("codex"));

        let revocation = grants.on_logout("codex");
        assert_eq!(revocation.cancelled_gateway_logins, vec!["gw-login-1"]);
        assert!(!grants.has_pending_gateway_login("codex"));
        assert!(!binding.can_retry_http());
        assert!(!binding.can_reuse_ws());
        tokio::time::timeout(Duration::from_secs(1), binding.wait_revoked())
            .await
            .expect("revocation waiter wakes immediately");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn provider_auth_command_discards_stderr_so_failing_scripts_never_leak_secrets() {
        let secret = "sk-auth-script-canary-99887766";
        let err = run_provider_auth_command(
            Path::new("/bin/sh"),
            &[
                "-c".into(),
                format!("echo 'FATAL token={secret}' >&2; exit 42").into(),
            ],
            &[],
            None,
            Duration::from_secs(5),
        )
        .await
        .expect_err("failing script must error");
        assert_eq!(err, AuthCommandError::NonZeroExit { code: Some(42) });
        assert!(!err.to_string().contains(secret), "secret leaked: {err}");
    }
}
