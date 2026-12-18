//! Bound invites and code join with its rendezvous.
//!
//! Ports: `pen/internal/daemon/boundinvite.go`, `codejoin.go`, `codejoin_relay.go`, `pen/internal/mesh/{bound,invitestatus}.go`.
//!
//! Owner: lane P2-G (account), part `codes`.

#[allow(dead_code)] // Bound-book transitions await the membership lock/commit integration.
mod book;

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
