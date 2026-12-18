//! The joining node's side: device login, login flights, the account join controller, vouch and account deletion.
//!
//! Ports: `pen/internal/daemon/account.go` (login, AccountJoin, SyncApproved, FinishJoin, delete), `account_join.go`, `login_flight.go`, `vouch.go`.
//!
//! Owner: lane P2-G (account), part `joiner`.

use std::sync::Arc;

use super::Account;
use crate::runtime::{Core, Install};

/// This part's settings.
#[derive(Debug, Clone, Default)]
pub struct Options {}

/// This part's state.
#[derive(Debug, Default)]
pub(crate) struct Part {}

impl Part {
    pub(crate) fn new(_core: &Arc<Core>, _opts: &Options) -> Result<Self, String> {
        Ok(Part {})
    }
}

/// Registers this part's ops, desks and tasks.
pub(crate) fn install(_acct: &Arc<Account>, _at: &mut Install<'_>) -> Result<(), String> {
    Ok(())
}
