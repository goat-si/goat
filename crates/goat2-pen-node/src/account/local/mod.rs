//! This node's account state, the entitlement the uplinks present and its refresh, status, logout and sign-out.
//!
//! Ports: `pen/internal/daemon/account.go` (local state, entitlement, status, logout), `entitlement_refresh.go`, `signout.go`, `wallsleep.go`.
//!
//! Owner: lane P2-G (account), part `local`.

use std::sync::Arc;

use super::Account;
use crate::runtime::{Core, Install};

/// The entitlement the uplinks present (P2-C's [`crate::links::Entitlement`]); created before install.
#[derive(Debug, Default)]
pub struct EntitlementCell {}

impl crate::links::Entitlement for EntitlementCell {
    fn token(&self) -> String {
        String::new()
    }
}

/// This part's settings.
#[derive(Debug, Clone, Default)]
pub struct Options {}

/// This part's state.
#[derive(Debug, Default)]
pub(crate) struct Part {}

impl Part {
    pub(crate) fn new(
        _core: &Arc<Core>,
        _opts: &Options,
        _entitlement: Arc<EntitlementCell>,
    ) -> Result<Self, String> {
        Ok(Part {})
    }
}

/// Registers this part's ops, desks and tasks.
pub(crate) fn install(_acct: &Arc<Account>, _at: &mut Install<'_>) -> Result<(), String> {
    Ok(())
}
