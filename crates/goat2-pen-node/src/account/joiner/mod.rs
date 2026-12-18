//! The joining node's side: device login, login flights, the account join controller, vouch and account deletion.
//!
//! Ports: `pen/internal/daemon/account.go` (login, AccountJoin, SyncApproved, FinishJoin, delete), `account_join.go`, `login_flight.go`, `vouch.go`.
//!
//! Owner: lane P2-G (account), part `joiner`.

mod starts;

use std::sync::Arc;

use super::Account;
use crate::runtime::{Core, Install};

/// This part's settings.
#[derive(Debug, Clone, Default)]
pub struct Options {}

/// This part's state.
#[derive(Debug)]
pub(crate) struct Part {
    starts: starts::Starts,
}

impl Part {
    pub(crate) fn new(core: &Arc<Core>, _opts: &Options) -> Result<Self, String> {
        Ok(Part {
            starts: starts::Starts::load(
                core.home().clone(),
                chrono::Utc::now().timestamp_millis(),
            ),
        })
    }
}

/// Registers this part's ops, desks and tasks.
pub(crate) fn install(_acct: &Arc<Account>, _at: &mut Install<'_>) -> Result<(), String> {
    Ok(())
}

impl Account {
    /// Snapshot the device login start fence before requesting a code (login_flight.go:119-124).
    pub fn login_start_fence_now(&self) -> u64 {
        self.joiner.starts.fence_now()
    }

    /// Record a start against its fence (login_flight.go:126-151).
    pub fn note_login_start(
        &self,
        code: &str,
        fence: u64,
        expires_ms: i64,
        now_ms: i64,
    ) -> Result<(), String> {
        self.joiner
            .starts
            .note_start(code, fence, expires_ms, now_ms)
    }

    /// Inspect a start. Flight acquisition must check this under the same lock as `forget`
    /// (login_flight.go:167-177); this method alone cannot authorize a flight.
    pub fn login_start_is_valid(&self, code: &str, now_ms: i64) -> bool {
        self.joiner.starts.contains(code, now_ms)
    }

    /// Fence persisted starts. This alone does not cancel active flights (login_flight.go:239-269).
    pub fn forget_login_starts(&self) -> Result<(), String> {
        self.joiner.starts.forget_starts()
    }
}
