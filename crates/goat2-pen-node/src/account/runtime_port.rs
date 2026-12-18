//! The account lane as P2-A's account gate ([`AccountGate`], P2-G hand-off 7): the runtime's uplink start follows
//! [`Account::relay_start`] (the gate, then the deletion hold, `daemon.go:824-852`), its reach loop runs
//! [`Account::reconcile_account_uplinks`] (`reach.go:94-114`), and a pending sign-out is honoured by
//! [`Account::honour_sign_out_request`] before the first uplink and every second (`daemon.go:670-680`,
//! `signout.go:12-46`) instead of failing the node closed.
//!
//! Owner: the P2-2b integrator (`P2-2b-wire`).

use std::sync::{Arc, Weak};

use futures_util::future::BoxFuture;

use super::{Account, RelayStart};
use crate::runtime::ports::{AccountGate, RelayStartDecision};
use crate::runtime::{Core, Install};

/// The gate, holding the account weakly (the core's ports must not keep the lane alive).
struct Gate(Weak<Account>);

impl AccountGate for Gate {
    fn relay_start(&self, core: &Core) -> RelayStartDecision {
        match self.0.upgrade().map(|a| a.relay_start()) {
            Some(RelayStart::Open) => RelayStartDecision::Open,
            Some(RelayStart::AccountDeleted) => RelayStartDecision::AccountDeleted,
            Some(RelayStart::Anonymous) => RelayStartDecision::Anonymous,
            // the lane is gone (the daemon is stopping): the signed-out policy
            None if core.allow_relay_uplinks() => RelayStartDecision::Open,
            None => RelayStartDecision::Anonymous,
        }
    }

    fn reconcile_uplinks(&self) {
        if let Some(a) = self.0.upgrade() {
            a.reconcile_account_uplinks(false);
        }
    }

    fn honour_sign_out(&self) -> BoxFuture<'static, ()> {
        let w = self.0.clone();
        Box::pin(async move {
            if let Some(a) = w.upgrade() {
                a.honour_sign_out_request().await;
            }
        })
    }
}

/// Installs the gate (the lane's install, after its parts).
pub(crate) fn install(acct: &Arc<Account>, at: &mut Install<'_>) -> Result<(), String> {
    at.accounts(Arc::new(Gate(Arc::downgrade(acct))))
}
