//! The node's invite book (Go's `mesh.Invites`): live invites and the terminal entries bound invites reached, persisted in
//! offers.json through `goat2_pen_store::offers`. This lane creates only plain invites; bound entries are honoured on a
//! join (a bound invite admits only its subject) and settled as Go settles them, so a switch back to Go finds the book
//! it left (D7). The bound transitions (create, cancel, status, ack, cancel all) are P2-G's: they run through
//! [`InviteBook::hold`], which the account lane's `BoundBook` port wraps (`account/codes/port.rs`).
//!
//! Every change runs under the book's lock and is written before it takes effect, except an ordinary invite's burn,
//! which drops the invite first, as Go does (`invites.go:152-191`). A retired book (the node's mesh was replaced) writes
//! nothing more. The signals and end hooks an invite's maker waits on fire in the same hold of the lock that commits the
//! event.
//!
//! The book keeps a sweep epoch, raised under its lock by each sweep of an account deletion (`CancelAllLive` through
//! the account lane's `BoundBook::sweep`, `account.go:2088`) even when it cancels nothing. A maker reads it when it
//! starts (before its deletion check and its relay selection) and the creation is refused under the lock when it moved
//! or a deletion runs ([`InviteBook::create`], the account lane's bound mint), so no invite decided before a sweep is
//! published after it. Go has no epoch: `createInviteNotify` samples `isAccountDeleting` once, before
//! `requireRelaysForInvite` and the lock (`control.go:733-760`).
//!
//! Secrets (`invites.go:458-493`, where Go clears a cancelled invite's secret once `commitLocked` succeeded; the store's
//! `Invite.secret` is a plain `Vec`): every commit wipes the `next` book it was given when its write fails, and the
//! book it replaced when it succeeds (the new book holds its own copies of the live secrets).
//!
//! Owner: lane P2-B (membership). Ports `pen/internal/mesh/invites.go` (`Create`, `CreateNotify`, `Lookup`, `Burn`,
//! `Prune`, `AnyLive`, `WaitExpiry`, `Retire`, `commitLocked`), `pen/internal/mesh/bound.go:79-128` (the book side of
//! `CreateBoundNotify`: the waiter attached in the commit) and `pen/internal/daemon/logcap.go:62-72` (`pruneInvites`).

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};

use goat2_pen_proto::identity::fill_random;
use goat2_pen_proto::mesh::record::CardBody;
use goat2_pen_proto::noise::invite_id;
use goat2_pen_store::Home;
use goat2_pen_store::offers::{
    INVITE_ABSENT, INVITE_BURNED, INVITE_CANCELLED, INVITE_EXPIRED, INVITE_LIVE, Invite, Offers,
};
use tokio::sync::watch;
use zeroize::{Zeroize as _, Zeroizing};

/// What ended a live invite its maker waits on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ended {
    Burned,
    Cancelled,
}

/// A bound invite's waiter (the account lane's `invite` with `wait`): called once, under the book's lock, with what
/// ended the invite (Go closes `Signals.Burned` or `Signals.Cancelled` there, `invites.go:205-209`).
pub type EndHook = Arc<dyn Fn(Ended) + Send + Sync>;

/// The pair of signals an invite's maker waits on (Go's `Signals`): set once, under the book's lock.
#[derive(Debug, Clone)]
pub struct Signals(Arc<watch::Sender<Option<Ended>>>);

impl Default for Signals {
    fn default() -> Self {
        Signals(Arc::new(watch::channel(None).0))
    }
}

impl Signals {
    /// What ended the invite, if anything did.
    pub fn ended(&self) -> Option<Ended> {
        *self.0.borrow()
    }

    /// Waits until the invite is burned or cancelled.
    pub async fn wait(&self) -> Ended {
        let mut rx = self.0.subscribe();
        loop {
            if let Some(e) = *rx.borrow_and_update() {
                return e;
            }
            if rx.changed().await.is_err() {
                // the sender lives in self, so this cannot happen; never invent an outcome
                std::future::pending::<()>().await;
            }
        }
    }

    fn fire(&self, e: Ended) {
        self.0.send_if_modified(|s| {
            if s.is_none() {
                *s = Some(e);
                return true;
            }
            false
        });
    }
}

/// The answer of [`InviteBook::wait_expiry`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExpiryState {
    /// Still live by the node's clock: wait this many more milliseconds.
    Live(i64),
    /// Burned, cancelled or expired (the store's state names).
    Ended(&'static str),
}

/// The refusal of a burn of an invite that is gone (Go's text).
pub const USED_OR_EXPIRED: &str = "invite already used or expired";
/// The refusal of a burn by a card a bound invite does not name.
pub const NOT_THIS_CARD: &str = "card does not match this invite";
/// A create after the mesh was replaced.
pub const RETIRED: &str =
    "this node's mesh changed while the invite was made; run goat2-pen invite again";

struct State {
    offers: Offers,
    signals: HashMap<String, Signals>,
    /// The end hooks of live bound invites, kept and dropped as `signals` are.
    hooks: HashMap<String, EndHook>,
    retired: bool,
    /// The sweep epoch (see the module docs).
    epoch: u64,
}

/// The invite book.
pub struct InviteBook {
    home: Home,
    st: Mutex<State>,
}

impl std::fmt::Debug for InviteBook {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InviteBook").finish_non_exhaustive()
    }
}

fn expired(x: &Invite, now: i64) -> bool {
    x.state.is_empty() && x.expires_at <= now
}

/// Zeroes an invite's secret and drops it.
fn wipe_invite(x: &mut Invite) {
    if let Some(mut s) = x.secret.take() {
        s.zeroize();
    }
}

/// Zeroes every secret a copy of the book holds (a `next` book a failed commit leaves, or the book a commit replaced).
fn wipe_offers(o: &mut Offers) {
    o.by_id.iter_mut().for_each(wipe_invite);
    o.fences.iter_mut().for_each(wipe_invite);
}

fn terminal(x: &Invite, state: &str, at: i64, nonce: &str) -> Invite {
    let mut inv = Invite::default();
    inv.id = x.id.clone();
    inv.subject = x.subject.clone();
    inv.mint_id = x.mint_id.clone();
    inv.state = state.into();
    inv.nonce = nonce.into();
    inv.at = at;
    inv
}

impl InviteBook {
    /// `LoadInvites` (the store moves an earlier-form bound entry to the current form at once).
    pub fn load(home: &Home) -> Result<InviteBook, String> {
        let offers = home.load_offers().map_err(|e| e.to_string())?;
        Ok(InviteBook {
            home: home.clone(),
            st: Mutex::new(State {
                offers,
                signals: HashMap::new(),
                hooks: HashMap::new(),
                retired: false,
                epoch: 0,
            }),
        })
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.st.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// An empty book that is already retired: it admits nobody, makes no invite and writes nothing (the placeholder
    /// while the mesh is being replaced).
    pub fn retired(home: &Home) -> InviteBook {
        InviteBook {
            home: home.clone(),
            st: Mutex::new(State {
                offers: Offers::default(),
                signals: HashMap::new(),
                hooks: HashMap::new(),
                retired: true,
                epoch: 0,
            }),
        }
    }

    /// `commitLocked`: settles expired invites, writes `next` (unless retired) and makes it the book; a failed write
    /// leaves the book as it was and wipes `next`, a successful one wipes the book it replaced. Signals and end hooks
    /// of invites that are gone or ended are dropped.
    fn commit(&self, st: &mut State, now: i64, mut next: Offers) -> Result<(), String> {
        if st.retired {
            next.settle(now);
        } else if let Err(e) = self.home.save_offers(&mut next, now) {
            wipe_offers(&mut next);
            return Err(e.to_string());
        }
        let mut old = std::mem::replace(&mut st.offers, next);
        wipe_offers(&mut old);
        let live: Vec<String> = st
            .offers
            .by_id
            .iter()
            .filter(|x| x.state.is_empty())
            .map(|x| x.id.clone())
            .collect();
        st.signals.retain(|id, _| live.contains(id));
        st.hooks.retain(|id, _| live.contains(id));
        Ok(())
    }

    fn save(&self, st: &mut State, now: i64) -> Result<(), String> {
        let next = st.offers.clone();
        self.commit(st, now, next)
    }

    /// `Retire`: the book writes offers.json no more.
    pub fn retire(&self) {
        self.lock().retired = true;
    }

    /// Undoes [`InviteBook::retire`] after a replacement that did not happen, writing the book back to offers.json.
    pub fn reopen(&self, now: i64) -> Result<(), String> {
        let mut st = self.lock();
        st.retired = false;
        self.save(&mut st, now)
    }

    /// The sweep epoch now (see the module docs): read it before deciding to make an invite and hand it to
    /// [`InviteBook::create`].
    pub fn epoch(&self) -> u64 {
        self.lock().epoch
    }

    /// `CreateNotify`: a plain invite valid for `ttl_ms`, saved; `sig` is attached to it. A failed write is returned
    /// and the invite is never handed out (Go keeps it in memory, where nothing can learn its secret). Refused with
    /// [`super::ACCOUNT_DELETING`], writing nothing, when the sweep epoch is no longer `since` (the maker's reading
    /// from [`InviteBook::epoch`]) or `deleting` (the live `isAccountDeleting`, an atomic read that takes no lock)
    /// holds under the book's lock.
    pub fn create(
        &self,
        ttl_ms: i64,
        now: i64,
        sig: Option<Signals>,
        since: u64,
        deleting: impl FnOnce() -> bool,
    ) -> Result<Invite, String> {
        let mut secret = Zeroizing::new([0u8; 32]);
        fill_random(secret.as_mut()).map_err(|e| e.to_string())?;
        let mut x = Invite::default();
        x.id = invite_id(self.home.channel(), secret.as_ref());
        x.secret = Some(secret.to_vec());
        x.expires_at = now.saturating_add(ttl_ms);
        drop(secret);
        let mut st = self.lock();
        if st.retired {
            wipe_invite(&mut x);
            return Err(RETIRED.into());
        }
        if st.epoch != since || deleting() {
            wipe_invite(&mut x);
            return Err(super::ACCOUNT_DELETING.into());
        }
        let mut next = st.offers.clone();
        match next.by_id.iter_mut().find(|e| e.id == x.id) {
            Some(slot) => *slot = x.clone(),
            None => next.by_id.push(x.clone()),
        }
        if let Some(s) = sig {
            st.signals.insert(x.id.clone(), s);
        }
        match self.commit(&mut st, now, next) {
            Ok(()) => Ok(x),
            Err(e) => {
                st.signals.remove(&x.id);
                wipe_invite(&mut x);
                Err(e)
            }
        }
    }

    /// `Lookup`: a live (unexpired, unused) invite.
    pub fn lookup(&self, id: &str, now: i64) -> Option<Invite> {
        let mut st = self.lock();
        let x = st.offers.by_id.iter().find(|x| x.id == id)?.clone();
        if !x.state.is_empty() {
            return None;
        }
        if expired(&x, now) {
            // refused either way; a failed write leaves the secret for the next save
            let _ = self.save(&mut st, now);
            return None;
        }
        Some(x)
    }

    /// `Burn`: uses invite `id` for the joiner whose card is `cb`; only one caller ever succeeds, and a bound invite
    /// only for its subject (judged at `clock()` under the lock; a plain one at `now`, when the join began).
    pub fn burn(
        &self,
        id: &str,
        now: i64,
        cb: &CardBody,
        clock: impl Fn() -> i64,
    ) -> Result<(), String> {
        let mut st = self.lock();
        let Some(x) = st
            .offers
            .by_id
            .iter()
            .find(|x| x.id == id && x.state.is_empty())
            .cloned()
        else {
            return Err(USED_OR_EXPIRED.into());
        };
        let now = if x.subject.is_some() { clock() } else { now };
        if expired(&x, now) {
            self.save(&mut st, now)?;
            return Err(USED_OR_EXPIRED.into());
        }
        if x.subject.as_ref().is_some_and(|s| !s.admits(cb)) {
            return Err(NOT_THIS_CARD.into());
        }
        let sig = st.signals.get(id).cloned();
        let hook = st.hooks.get(id).cloned();
        let res = if x.subject.is_none() {
            st.offers.by_id.retain(|e| e.id != id);
            self.save(&mut st, now)
        } else {
            let mut next = st.offers.clone();
            if let Some(slot) = next.by_id.iter_mut().find(|e| e.id == id) {
                *slot = terminal(&x, INVITE_BURNED, now, &cb.nonce);
            }
            self.commit(&mut st, now, next)
        };
        if res.is_ok() {
            if let Some(s) = sig {
                s.fire(Ended::Burned);
            }
            if let Some(h) = hook {
                h(Ended::Burned);
            }
        }
        res
    }

    /// `Prune`: drops expired plain invites and keeps expired bound ones as expired entries.
    pub fn prune(&self, now: i64) -> Result<(), String> {
        let mut st = self.lock();
        if st.offers.rewrite || st.offers.by_id.iter().any(|x| expired(x, now)) {
            return self.save(&mut st, now);
        }
        Ok(())
    }

    /// `AnyLive`: a live invite (unexpired, unused, not cancelled), bound or not.
    pub fn any_live(&self, now: i64) -> bool {
        self.lock()
            .offers
            .by_id
            .iter()
            .any(|x| x.state.is_empty() && !expired(x, now))
    }

    /// `WaitExpiry`: what a wait on invite `id` answers when its timer fires (`invites.go:211-245`). An expiry is
    /// written before it is answered, so no burn comes after it; a failed write is returned.
    pub fn wait_expiry(
        &self,
        id: &str,
        sig: &Signals,
        clock: impl Fn() -> i64,
    ) -> Result<ExpiryState, String> {
        let mut st = self.lock();
        match sig.ended() {
            Some(Ended::Burned) => return Ok(ExpiryState::Ended(INVITE_BURNED)),
            Some(Ended::Cancelled) => return Ok(ExpiryState::Ended(INVITE_CANCELLED)),
            None => {}
        }
        let now = clock();
        match st.offers.by_id.iter().find(|x| x.id == id).cloned() {
            Some(x) if x.state == INVITE_BURNED => Ok(ExpiryState::Ended(INVITE_BURNED)),
            Some(x) if x.state == INVITE_CANCELLED => Ok(ExpiryState::Ended(INVITE_CANCELLED)),
            Some(x) if !x.state.is_empty() => Ok(ExpiryState::Ended(INVITE_EXPIRED)),
            Some(x) if !expired(&x, now) => Ok(ExpiryState::Live(x.expires_at - now)),
            _ => {
                self.save(&mut st, now)?;
                Ok(ExpiryState::Ended(INVITE_EXPIRED))
            }
        }
    }

    /// The state invite `id` is in (Go's state names; tests and diagnostics).
    pub fn state_of(&self, id: &str, now: i64) -> &'static str {
        match self.lock().offers.by_id.iter().find(|x| x.id == id) {
            None => INVITE_ABSENT,
            Some(x) if x.state == INVITE_BURNED => INVITE_BURNED,
            Some(x) if x.state == INVITE_CANCELLED => INVITE_CANCELLED,
            Some(x) if !x.state.is_empty() || expired(x, now) => INVITE_EXPIRED,
            Some(_) => INVITE_LIVE,
        }
    }

    /// Takes the book's lock for one bound transition of the account lane (its `BoundBook::transact`); the lock is
    /// released when the returned hold drops.
    pub(crate) fn hold(&self) -> Held<'_> {
        Held {
            book: self,
            st: self.lock(),
        }
    }
}

/// The book under its lock, for one bound transition ([`InviteBook::hold`]).
pub(crate) struct Held<'a> {
    book: &'a InviteBook,
    st: MutexGuard<'a, State>,
}

impl Held<'_> {
    /// The entries and fences as they are.
    pub(crate) fn offers(&self) -> &Offers {
        &self.st.offers
    }

    /// `retired`: the node's mesh was replaced; this book writes nothing more.
    pub(crate) fn retired(&self) -> bool {
        self.st.retired
    }

    /// The sweep epoch.
    pub(crate) fn epoch(&self) -> u64 {
        self.st.epoch
    }

    /// Raises the sweep epoch: this hold is a sweep of an account deletion.
    pub(crate) fn raise_epoch(&mut self) {
        self.st.epoch = self.st.epoch.wrapping_add(1);
    }

    /// `saveLocked(now)`: commits the book as it is (expired entries settle).
    pub(crate) fn save(&mut self, now: i64) -> Result<(), String> {
        self.book.save(&mut self.st, now)
    }

    /// `commitLocked(now, next)` of a bound transition: on success `attach` is attached to its invite (after the
    /// commit, so the retain of live invites keeps it), then the signals and end hooks of `cancelled` (looked up before
    /// the commit) fire [`Ended::Cancelled`]; a failed write changes nothing and fires nothing.
    pub(crate) fn commit(
        &mut self,
        now: i64,
        next: Offers,
        attach: Option<(String, EndHook)>,
        cancelled: &[String],
    ) -> Result<(), String> {
        let sigs: Vec<Signals> = cancelled
            .iter()
            .filter_map(|id| self.st.signals.get(id).cloned())
            .collect();
        let hooks: Vec<EndHook> = cancelled
            .iter()
            .filter_map(|id| self.st.hooks.get(id).cloned())
            .collect();
        self.book.commit(&mut self.st, now, next)?;
        if let Some((id, h)) = attach {
            self.st.hooks.insert(id, h);
        }
        for s in sigs {
            s.fire(Ended::Cancelled);
        }
        for h in hooks {
            h(Ended::Cancelled);
        }
        Ok(())
    }
}
