//! A member's side of account joins: the kind 0x04 protocol, the pending book, approvals, QR, binding and forgets.
//!
//! Ports: `pen/internal/mesh/account.go`, `pen/internal/daemon/account.go` (admission, approve, deny, bind, forgetRevoked), `account_qr.go`, `pending.go`, `forgets.go`, `lockout.go`, the `shared.go` pending helpers.
//!
//! Owner: lane P2-G (account), part `admission`.

use std::sync::Arc;

use super::Account;
use crate::runtime::{Core, Install};

mod forgets;
mod pending;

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
