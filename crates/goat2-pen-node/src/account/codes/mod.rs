//! Bound invites and code join with its rendezvous.
//!
//! Ports: `pen/internal/daemon/boundinvite.go`, `codejoin.go`, `codejoin_relay.go`, `pen/internal/mesh/{bound,invitestatus}.go`.
//!
//! Owner: lane P2-G (account), part `codes`.

#[allow(dead_code)] // Bound-book transitions await the membership lock/commit integration.
mod book;
#[allow(dead_code)] // Used when the code-join handler is installed.
mod validate;

use std::sync::Arc;
use std::time::Duration;

use super::Account;
use crate::runtime::{Core, Install};

/// This part's settings.
#[derive(Debug, Clone)]
pub struct Options {
    /// Maximum lifetime of a pending code join.
    pub code_join_ttl: Duration,
    /// Deadline for the joiner's initial hello.
    pub code_join_hello_timeout: Duration,
    /// Lifetime of a rendezvous without renewal.
    pub rendezvous_ttl: Duration,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            code_join_ttl: Duration::from_secs(600),
            code_join_hello_timeout: Duration::from_secs(5),
            rendezvous_ttl: Duration::from_secs(600),
        }
    }
}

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
