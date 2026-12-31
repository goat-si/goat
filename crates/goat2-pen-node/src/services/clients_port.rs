//! Lane P2-H's view of the registrations ([`crate::clients::Registrations`] over the live book) and the hook through which
//! this lane tells P2-H about changes it made visible ([`ClientEvents`]), plus the two account-deletion calls of
//! `account.go:2364-2420` (`clearServiceInvites`, `revokeAllServiceClientsWithIDs`).
//!
//! Ordering. Lane P2-H records a handshake or a session first and checks the registration after (its
//! `clients/ports.rs` "Atomicity"). So every change here that ends what a client relies on is made visible in the book
//! first, under the book's lock, and only then is [`ClientEvents`] called: a check that ran before the change finds the
//! record, one that runs after sees the change.
//!
//! Owner: lane P2-E (services), added by the P2-2b integration. Ports `admitPairing`'s spend
//! (`pen/internal/daemon/clients.go:262-284`), `registerClient`'s burn (`clients.go:301-340`), `listedAnywhere`
//! (`clients.go:287-297`), `deliverTo` for a client (`services.go:347-404`), `acquire` (`services.go:234-249`), and
//! `account.go:2364-2420`.

use std::net::Shutdown;
use std::sync::{Arc, Weak};

use futures_util::future::BoxFuture;
use goat2_pen_proto::control::holder::{
    BROWSER_SERVICE, CLIENTS_SERVICE, HolderClient, invite_spent_line,
};
use zeroize::Zeroizing;

use super::book::{Abort, Book, Reg};
use super::deliver::{DeliveryError, cause};
use super::gate::Gate;
use super::lane::Services;
use crate::clients::{CommitFn, Delivered, Goat2Reg, Holder, Registrations};
use crate::runtime::Core;

/// What lane P2-H does when this lane changed what admitted its clients. Called with no lock held, after the change is
/// visible in the book.
pub trait ClientEvents: Send + Sync {
    /// `isAccountDeleting` (`account.go:100`): `service.clients` with a non-empty list and `service.invite` are refused
    /// while an account deletion runs (`clientops.go:315,458`). Read when such an op is parsed and again under the
    /// book's lock when it is decided, so it must neither take a lock of this lane nor call into it (Go's is an atomic
    /// load).
    fn account_deleting(&self) -> bool;
    /// `endRegistration` (`clients.go:442-480`): registration `reg` ended (or was replaced); returns once every client
    /// and pairing session it admitted, and every handshake under it, is closed.
    fn registration_ended<'a>(&'a self, reg: &'a str) -> BoxFuture<'a, ()>;
    /// The tail of `opClients` (`clientops.go:362-384`): registration `reg` applied `list`; returns once the sessions
    /// and handshakes of keys it dropped are closed. `dropped_ids` are the client ids the previous list held and this
    /// one does not, sorted (`notifyPushRevokeForDevicesAsync`).
    fn clients_changed<'a>(
        &'a self,
        reg: &'a str,
        list: &'a [HolderClient],
        dropped_ids: &'a [String],
    ) -> BoxFuture<'a, ()>;
    /// The tail of `revokeAllServiceClientsWithIDs` (`account.go:2408-2418`): every client session and handshake is
    /// closed; returns once they are, with the number of sessions.
    fn revoke_all_clients(&self) -> BoxFuture<'_, usize>;
}

/// A client delivery committed to its registration; dropping it uncommits.
struct OwnedCommit {
    svc: Arc<Services>,
    reg: Arc<Reg>,
    key: u64,
}

impl Drop for OwnedCommit {
    fn drop(&mut self) {
        self.svc.book.uncommit(&self.reg, self.key);
    }
}

/// The live goat2 registration with id `id` and whether it is current, under the book's lock.
fn goat2_by_id<R>(
    book: &Book,
    id: &str,
    f: impl FnOnce(&Arc<Reg>, &mut super::book::RegState) -> R,
) -> Option<R> {
    let reg = book.lookup(CLIENTS_SERVICE).filter(|r| r.id == id)?;
    book.with(&reg, |current, rs| current.then(|| f(&reg, rs)))
}

/// [`Registrations`] over this lane's book.
struct Regs(Arc<Services>);

impl Registrations for Regs {
    fn holder(&self, name: &str, noise_pub: &str) -> Holder {
        let Some(reg) = self.0.book.lookup(name) else {
            return Holder::None;
        };
        self.0.book.with(&reg, |current, rs| {
            if !current {
                Holder::None
            } else if reg.name == BROWSER_SERVICE {
                Holder::Browser {
                    id: reg.id.clone(),
                    listed: rs.clients.contains_key(noise_pub),
                }
            } else if reg.name != CLIENTS_SERVICE {
                Holder::Other
            } else {
                Holder::Goat2(Goat2Reg {
                    id: reg.id.clone(),
                    generation: rs.generation,
                    vouched: rs.vouched,
                    listed: rs.clients.get(noise_pub).cloned(),
                })
            }
        })
    }

    fn current(&self, reg: &str) -> bool {
        self.0.book.current_id(reg)
    }

    fn service(&self, reg: &str) -> Option<String> {
        self.0.book.by_id(reg).map(|r| r.name.clone())
    }

    fn listed(&self, reg: &str, noise_pub: &str) -> Option<HolderClient> {
        let book = &self.0.book;
        let r = book.by_id(reg)?;
        book.with(&r, |current, rs| {
            current
                .then(|| rs.clients.get(noise_pub).cloned())
                .flatten()
        })
    }

    fn listed_anywhere(&self, noise_pub: &str) -> bool {
        self.0.book.listed_anywhere(noise_pub)
    }

    fn client_by_id(&self, id: &str) -> Option<HolderClient> {
        self.0.book.client_by_id(id)
    }

    fn pairing_open(&self, reg: &str, invite: &str, now: &dyn Fn() -> i64) -> bool {
        goat2_by_id(&self.0.book, reg, |_, rs| {
            let now = now();
            rs.invite
                .as_ref()
                .is_some_and(|i| i.id == invite && !i.burned && now < i.expires_ms && i.budget >= 1)
        })
        .unwrap_or(false)
    }

    fn spend_pairing(
        &self,
        reg: &str,
        invite: &str,
        now: &dyn Fn() -> i64,
    ) -> Option<(Zeroizing<[u8; 32]>, u64)> {
        goat2_by_id(&self.0.book, reg, |r, rs| {
            let now = now();
            let i = rs
                .invite
                .as_mut()
                .filter(|i| i.id == invite && !i.burned && now < i.expires_ms && i.budget >= 1)?;
            i.budget -= 1;
            if i.budget == 0 {
                r.queue.push(invite_spent_line(&i.id, false));
            }
            Some((i.psk.clone(), i.instance))
        })
        .flatten()
    }

    fn burn_pairing(&self, reg: &str, instance: u64, now: &dyn Fn() -> i64) -> bool {
        goat2_by_id(&self.0.book, reg, |r, rs| {
            let now = now();
            let Some(i) = rs
                .invite
                .as_mut()
                .filter(|i| i.instance == instance && !i.burned && now < i.expires_ms)
            else {
                return false;
            };
            // The burn: one step under the book's lock (contract "Service invites").
            i.burned = true;
            r.queue.push(invite_spent_line(&i.id, true));
            true
        })
        .unwrap_or(false)
    }

    fn deliver(
        &self,
        core: Arc<Core>,
        reg: String,
        _remote: [u8; 32],
        commit: CommitFn,
    ) -> BoxFuture<'static, Result<Delivered, DeliveryError>> {
        let svc = Arc::clone(&self.0);
        Box::pin(async move {
            let ended = || DeliveryError {
                cause: cause::REPLACED,
                error: "the registration ended during the delivery".into(),
            };
            let r = svc.book.by_id(&reg).ok_or_else(ended)?;
            let gate: Abort = Gate::new();
            let (conn, committed) = svc.deliver_to(&core, &r, Arc::clone(&gate), commit).await?;
            let (r, key) = committed.detach();
            let commit = OwnedCommit {
                svc: Arc::clone(&svc),
                reg: r,
                key,
            };
            // The registration's end closes the connection it delivered, as `endRegistration`'s `closeAll(conns)`.
            let std = conn.into_std().map_err(|e| DeliveryError {
                cause: cause::MALFORMED,
                error: e.to_string(),
            })?;
            let held = std.try_clone().map_err(|e| DeliveryError {
                cause: cause::MALFORMED,
                error: e.to_string(),
            })?;
            let conn = tokio::net::TcpStream::from_std(std).map_err(|e| DeliveryError {
                cause: cause::MALFORMED,
                error: e.to_string(),
            })?;
            gate.on_close(Box::new(move || {
                let _ = held.shutdown(Shutdown::Both);
            }));
            Ok(Delivered {
                conn,
                commit: Box::new(commit),
            })
        })
    }

    fn acquire(&self) -> Option<Box<dyn Send>> {
        Arc::clone(&self.0.deliveries)
            .try_acquire_owned()
            .ok()
            .map(|p| Box::new(p) as Box<dyn Send>)
    }
}

impl Services {
    /// Lane P2-H's [`Registrations`] over this lane's live book (`ClientsConfig::registrations`).
    pub fn client_registrations(self: &Arc<Self>) -> Arc<dyn Registrations> {
        Arc::new(Regs(Arc::clone(self)))
    }

    /// Sets lane P2-H's hook (once; it is held weakly, so the clients lane is not kept alive by this one).
    pub fn set_client_events(&self, events: Weak<dyn ClientEvents>) -> Result<(), String> {
        self.events
            .set(events)
            .map_err(|_| "services: the client events hook is already set".to_owned())
    }

    /// The hook, while the clients lane lives.
    pub(crate) fn client_events(&self) -> Option<Arc<dyn ClientEvents>> {
        self.events.get().and_then(Weak::upgrade)
    }

    /// `clearServiceInvites` (`account.go:2364-2376`): drops (and wipes) every registration's service invite; how many.
    pub fn clear_service_invites(&self) -> usize {
        self.book.clear_invites()
    }

    /// `revokeAllServiceClientsWithIDs` (`account.go:2383-2420`): forgets every registration's client list and invite
    /// (a registration that listed clients raises its generation and counts it vouched, so a revoked phone reads
    /// `unlisted` rather than retrying), then closes every client session and handshake and waits for them. Returns the
    /// clients revoked, the sessions closed and the revoked client ids.
    pub async fn revoke_all_service_clients_with_ids(&self) -> (usize, usize, Vec<String>) {
        let (revoked, ids) = self.book.revoke_all_clients();
        let closed = match self.client_events() {
            Some(ev) => ev.revoke_all_clients().await,
            None => 0,
        };
        (revoked, closed, ids)
    }
}
