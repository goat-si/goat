//! The account lane as lane P2-H's [`AccountPort`] (P2-G hand-off 5, P2-H Open Gap 1).
//!
//! The clients lane is built before the account lane is installed, so [`AccountClients`] is late bound: until
//! [`AccountClients::set`] it answers as Go's daemon with no account ([`NoAccount`]: not deleting, not signed in,
//! no denial, its own lock), and from then on through the account:
//!
//! - `deleting`: `isAccountDeleting` (`account.go:100`);
//! - `sign_in`: `d.localAcct != nil`, `d.localAcct.AccountID` and `d.acctGen` (`account_room_key.go:519-541`,
//!   `phone_account_admit.go:268,335,396`);
//! - `denied` / `deny`: the pending book's 24-hour deny cooldown, `pending.isDenied` and `pending.denyKey`
//!   (`phone_account_admit.go:336,380,399`, `clients.go:152`);
//! - `lock`: `acctSave`;
//! - `notify_push_revoke`: `notifyPushRevokeForDevicesAsync` (`account.go:2505-2523`).
//!
//! It holds the account strongly (the lock it hands out borrows it); the account lane holds the clients lane only
//! weakly ([`crate::clients::AccountHooks`]), so the two never keep each other alive.
//!
//! Owner: lane P2-G (account), added by the P2-2b integration.

use std::sync::atomic::Ordering;
use std::sync::{Arc, OnceLock};

use super::Account;
use crate::clients::{AccountLock, AccountPort, DeniedPhone, NoAccount, SignIn};

/// The late-bound account port (see the module docs).
#[derive(Debug, Default)]
pub struct AccountClients {
    account: OnceLock<Arc<Account>>,
    none: NoAccount,
}

impl AccountClients {
    /// An adapter answering as no account until [`Self::set`].
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// Binds the installed account (once).
    pub fn set(&self, account: &Arc<Account>) -> Result<(), String> {
        self.account
            .set(Arc::clone(account))
            .map_err(|_| "account: the clients port is already bound".to_owned())
    }
}

impl AccountPort for AccountClients {
    fn deleting(&self) -> bool {
        self.account.get().is_some_and(|a| a.is_account_deleting())
    }

    fn sign_in(&self) -> SignIn {
        let Some(a) = self.account.get() else {
            return self.none.sign_in();
        };
        let local = a
            .local
            .cell
            .with(|i| i.local_acct.as_ref().map(|s| s.account_id.clone()));
        SignIn {
            signed_in: local.is_some(),
            generation: a.shared.acct_gen.load(Ordering::SeqCst),
            account_id: local.unwrap_or_default(),
        }
    }

    fn denied(&self, sign_pub: &str, now_ms: i64) -> bool {
        match self.account.get() {
            Some(a) => a.pending_is_denied(sign_pub),
            None => self.none.denied(sign_pub, now_ms),
        }
    }

    fn deny(&self, who: &DeniedPhone<'_>, now_ms: i64) -> Result<(), String> {
        match self.account.get() {
            Some(a) => a.pending_deny_key(who.sign_pub, who.fingerprint, who.name, who.noise_pub),
            None => self.none.deny(who, now_ms),
        }
    }

    fn lock(&self) -> Box<dyn AccountLock + '_> {
        match self.account.get() {
            Some(a) => Box::new(a.acct_save()),
            None => self.none.lock(),
        }
    }

    fn notify_push_revoke(&self, device_ids: &[String]) {
        if let Some(a) = self.account.get() {
            a.notify_push_revoke_for_devices_async(device_ids);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Before the account lane is bound the port answers as Go's daemon with no account: not deleting, not signed in,
    /// nobody denied, a denial refused, and a lock of its own.
    #[test]
    fn an_unbound_port_answers_as_no_account() {
        let port = AccountClients::new();
        assert!(!port.deleting());
        assert_eq!(port.sign_in(), SignIn::default());
        assert!(!port.denied("k", 0));
        assert!(port.deny(&DeniedPhone::default(), 0).is_err());
        let held = port.lock();
        drop(held);
        port.notify_push_revoke(&["a".to_owned()]);
    }
}
