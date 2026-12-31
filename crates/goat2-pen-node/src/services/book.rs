//! The registrations: at most [`MAX_SERVICES`] names, each held by one control connection, the deliveries committed
//! to each, the v1.3+ state of the `goat2` registration (its client list, vouched generation and pairing invite), and
//! the rate limit of the delivery failure log. The book's lock is a leaf: nothing is called while it is held. When a
//! registration's own lock is needed too, the book's is taken first. The one read made under it is the account's
//! deleting flag ([`Book::with_no_deletion_since`]), an atomic load that takes no lock.
//!
//! Owner: lane P2-E (services). Ports `serviceBook` and `serviceReg` of `pen/internal/daemon/services.go:88-262`
//! and `phoneReachable` / `hasSoloBlocker` of `reach.go:35-71`.

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use goat2_pen_proto::control::holder::{BROWSER_SERVICE, CLIENTS_SERVICE, HolderClient};
use zeroize::Zeroizing;

use super::holder::HolderQueue;

/// Names one node holds at once (`maxServices`).
pub const MAX_SERVICES: usize = 8;

pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Ends one delivery (closes its local connection and its session).
pub(crate) type Abort = Arc<super::gate::Gate<()>>;

/// A replaced registration and the deliveries its end handed over.
pub(crate) type Replaced = (Arc<Reg>, Vec<Abort>);

/// A live service invite (`serviceInvite`); a replacement never revives it.
pub(crate) struct Invite {
    /// This invite's handle (Go compares the `*serviceInvite`, `clients.go:323`): never reused, also when a later
    /// invite takes the same id.
    pub instance: u64,
    pub id: String,
    pub psk: Zeroizing<[u8; 32]>,
    pub expires_ms: i64,
    pub budget: u32,
    pub burned: bool,
}

/// What a registration holds under its lock.
#[derive(Default)]
pub(crate) struct RegState {
    pub ended: bool,
    deliveries: HashMap<u64, Abort>,
    /// The last client list applied (0: none), and the one the program vouched for.
    pub generation: i64,
    pub vouched: i64,
    /// noisePub -> client, and id -> client.
    pub clients: BTreeMap<String, HolderClient>,
    pub clients_by_id: BTreeMap<String, HolderClient>,
    pub invite: Option<Invite>,
}

/// One registration; it lives as long as its holder's control connection.
pub(crate) struct Reg {
    pub id: String,
    pub name: String,
    pub port: u16,
    pub key: Zeroizing<[u8; 32]>,
    pub queue: Arc<HolderQueue>,
    /// Held from the book's add until the `registered` answer is written, so a replacement's `replaced` notice
    /// always follows it (Go's `wmu`).
    pub wmu: tokio::sync::Mutex<()>,
    pub st: Mutex<RegState>,
}

#[derive(Default)]
struct BookState {
    by_name: HashMap<String, Arc<Reg>>,
    next: u64,
    logged: HashMap<&'static str, i64>,
    /// Raised by each sweep of an account deletion (`clear_invites`, `revoke_all_clients`), so an op decided from an
    /// earlier reading of the book is refused instead of publishing into the swept state.
    epoch: u64,
}

/// The book.
#[derive(Default)]
pub(crate) struct Book {
    st: Mutex<BookState>,
    instances: AtomicU64,
}

/// The refusal of a ninth name.
pub(crate) fn too_many_services() -> String {
    format!("this node already holds {MAX_SERVICES} service names")
}

fn end_locked(st: &mut BookState, reg: &Arc<Reg>) -> Vec<Abort> {
    if st
        .by_name
        .get(&reg.name)
        .is_some_and(|r| Arc::ptr_eq(r, reg))
    {
        st.by_name.remove(&reg.name);
    }
    let mut rs = lock(&reg.st);
    if rs.ended {
        return Vec::new();
    }
    rs.ended = true;
    rs.clients.clear();
    rs.clients_by_id.clear();
    rs.invite = None;
    rs.deliveries.drain().map(|(_, a)| a).collect()
}

/// Runs `f` on `reg`'s state with the book's lock held (`st`), with whether `reg` is still current.
fn with_locked<R>(st: &BookState, reg: &Arc<Reg>, f: impl FnOnce(bool, &mut RegState) -> R) -> R {
    let current = st
        .by_name
        .get(&reg.name)
        .is_some_and(|r| Arc::ptr_eq(r, reg));
    let mut rs = lock(&reg.st);
    let current = current && !rs.ended;
    f(current, &mut rs)
}

impl Book {
    fn lock(&self) -> MutexGuard<'_, BookState> {
        lock(&self.st)
    }

    /// A fresh invite handle.
    pub fn next_instance(&self) -> u64 {
        self.instances.fetch_add(1, Ordering::SeqCst) + 1
    }

    /// The current registration with id `id`, if any.
    pub fn by_id(&self, id: &str) -> Option<Arc<Reg>> {
        self.lock().by_name.values().find(|r| r.id == id).cloned()
    }

    /// Whether registration `id` is current (held by its name and not ended).
    pub fn current_id(&self, id: &str) -> bool {
        let st = self.lock();
        st.by_name
            .values()
            .find(|r| r.id == id)
            .is_some_and(|r| !lock(&r.st).ended)
    }

    /// `listedAnywhere` (`clients.go:287-297`): some registration lists `key`.
    pub fn listed_anywhere(&self, key: &str) -> bool {
        let st = self.lock();
        st.by_name
            .values()
            .any(|r| lock(&r.st).clients.contains_key(key))
    }

    /// `clearServiceInvites` (`account.go:2364-2376`): every registration's invite is dropped (its PSK wiped on drop);
    /// how many there were. Raises the book's epoch.
    pub fn clear_invites(&self) -> usize {
        let mut st = self.lock();
        st.epoch = st.epoch.wrapping_add(1);
        st.by_name
            .values()
            .filter(|r| lock(&r.st).invite.take().is_some())
            .count()
    }

    /// The book half of `revokeAllServiceClientsWithIDs` (`account.go:2383-2407`): every registration forgets its list
    /// and invite; one that listed clients raises its generation and counts it vouched (so a revoked phone reads
    /// `unlisted`, and no `clients` line is pushed to its holder). The clients revoked and the ids of the phones among
    /// them (they name push devices; a browser is none). Raises the book's epoch.
    pub fn revoke_all_clients(&self) -> (usize, Vec<String>) {
        let mut st = self.lock();
        st.epoch = st.epoch.wrapping_add(1);
        let (mut revoked, mut ids) = (0, Vec::new());
        for r in st.by_name.values() {
            let mut rs = lock(&r.st);
            let had = !rs.clients.is_empty();
            revoked += rs.clients.len();
            if r.name == CLIENTS_SERVICE {
                ids.extend(
                    rs.clients
                        .values()
                        .filter(|c| !c.id.is_empty())
                        .map(|c| c.id.clone()),
                );
            }
            rs.clients.clear();
            rs.clients_by_id.clear();
            rs.invite = None;
            if had {
                rs.generation += 1;
                rs.vouched = rs.generation;
            }
        }
        (revoked, ids)
    }

    /// Makes `reg` current for its name; the registration it replaced (already ended) and that one's deliveries.
    pub fn add(&self, reg: &Arc<Reg>) -> Result<Option<Replaced>, String> {
        let mut st = self.lock();
        let old = st.by_name.get(&reg.name).cloned();
        if old.is_none() && st.by_name.len() >= MAX_SERVICES {
            return Err(too_many_services());
        }
        st.by_name.insert(reg.name.clone(), Arc::clone(reg));
        Ok(old.map(|old| {
            let doomed = end_locked(&mut st, &old);
            (old, doomed)
        }))
    }

    /// Ends `reg` (never a newer registration of its name); its deliveries, to close.
    pub fn end(&self, reg: &Arc<Reg>) -> Vec<Abort> {
        end_locked(&mut self.lock(), reg)
    }

    /// The current registration of `name`.
    pub fn lookup(&self, name: &str) -> Option<Arc<Reg>> {
        self.lock().by_name.get(name).cloned()
    }

    /// Runs `f` on `reg`'s state under the book's lock, with whether `reg` is still current.
    pub fn with<R>(&self, reg: &Arc<Reg>, f: impl FnOnce(bool, &mut RegState) -> R) -> R {
        with_locked(&self.lock(), reg, f)
    }

    /// The book's epoch now: read it before an op that publishes into the book is parsed, and hand it to
    /// [`Self::with_no_deletion_since`] when the op is decided.
    pub fn epoch(&self) -> u64 {
        self.lock().epoch
    }

    /// [`Self::with`] for an op an account deletion refuses (a non-empty `service.clients`, `service.invite`): `None`,
    /// without running `f`, when a sweep of the deletion ran since `epoch` was read or `deleting` (the live
    /// `isAccountDeleting`) holds under the book's lock. Go samples `isAccountDeleting` once, before `directCandidates`
    /// and the lock (`clientops.go:315,458,478-483`), so an op that read it before the deletion began could publish
    /// after `clearServiceInvites` and `revokeAllServiceClientsWithIDs` (`account.go:2364-2407`) swept the book. Here
    /// either the op's decision is ordered before a sweep (which then clears what it published) or it sees the sweep.
    pub fn with_no_deletion_since<R>(
        &self,
        reg: &Arc<Reg>,
        epoch: u64,
        deleting: impl FnOnce() -> bool,
        f: impl FnOnce(bool, &mut RegState) -> R,
    ) -> Option<R> {
        let st = self.lock();
        if st.epoch != epoch || deleting() {
            return None;
        }
        Some(with_locked(&st, reg, f))
    }

    /// Commits a delivery to `reg`, only while `reg` is still current; its key.
    pub fn commit(&self, reg: &Arc<Reg>, abort: Abort) -> Option<u64> {
        let mut st = self.lock();
        if !st
            .by_name
            .get(&reg.name)
            .is_some_and(|r| Arc::ptr_eq(r, reg))
        {
            return None;
        }
        let mut rs = lock(&reg.st);
        if rs.ended {
            return None;
        }
        st.next += 1;
        rs.deliveries.insert(st.next, abort);
        Some(st.next)
    }

    /// Forgets a delivery that ended by itself.
    pub fn uncommit(&self, reg: &Arc<Reg>, key: u64) {
        let _st = self.lock();
        lock(&reg.st).deliveries.remove(&key);
    }

    /// The names held now.
    pub fn len(&self) -> usize {
        self.lock().by_name.len()
    }

    /// `shouldLog`: whether `cause` was not logged in the last minute.
    pub fn should_log(&self, cause: &'static str, now_ms: i64) -> bool {
        let mut st = self.lock();
        if let Some(at) = st.logged.get(cause)
            && (0..60_000).contains(&(now_ms - at))
        {
            return false;
        }
        st.logged.insert(cause, now_ms);
        true
    }

    fn goat2<R>(&self, f: impl FnOnce(&RegState) -> R) -> Option<R> {
        self.live(CLIENTS_SERVICE, f)
    }

    fn live<R>(&self, name: &str, f: impl FnOnce(&RegState) -> R) -> Option<R> {
        let st = self.lock();
        let reg = st.by_name.get(name)?;
        let rs = lock(&reg.st);
        (!rs.ended).then(|| f(&rs))
    }

    /// The browser registration lists a browser, or has no list yet when `unknown` counts.
    fn lists_browser(&self, unknown: bool) -> bool {
        self.live(BROWSER_SERVICE, |rs| {
            !rs.clients.is_empty() || unknown && rs.generation == 0
        })
        .unwrap_or(false)
    }

    /// `phoneReachable`: the goat2 registration lists a phone or holds an unexpired pairing invite, or a browser is
    /// listed (it too reaches this node over a relay).
    pub fn phone_reachable(&self, now_ms: i64) -> bool {
        self.goat2(|rs| {
            !rs.clients.is_empty() || rs.invite.as_ref().is_some_and(|i| now_ms < i.expires_ms)
        })
        .unwrap_or(false)
            || self.lists_browser(false)
    }

    /// `hasSoloBlocker`: the goat2 registration holds paired clients, an unexpired pairing invite, or a list nobody
    /// vouched for, or the browser registration lists a browser or has not sent its list yet.
    pub fn has_solo_blocker(&self, now_ms: i64) -> bool {
        self.goat2(|rs| {
            !rs.clients.is_empty()
                || rs.invite.as_ref().is_some_and(|i| now_ms < i.expires_ms)
                || rs.generation == 0
                || rs.vouched != rs.generation
        })
        .unwrap_or(false)
            || self.lists_browser(true)
    }

    /// `lookupClientByID`: the listed client with `id` on the live goat2 registration.
    pub fn client_by_id(&self, id: &str) -> Option<HolderClient> {
        self.goat2(|rs| rs.clients_by_id.get(id).cloned()).flatten()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn goat2_reg() -> Arc<Reg> {
        Arc::new(Reg {
            id: "r1".into(),
            name: CLIENTS_SERVICE.into(),
            port: 1,
            key: Zeroizing::new([7; 32]),
            queue: HolderQueue::new(),
            wmu: tokio::sync::Mutex::new(()),
            st: Mutex::new(RegState::default()),
        })
    }

    /// Each sweep of an account deletion moves the epoch, so a decision taken from an epoch read before it is refused
    /// without running; a live deleting flag refuses too; otherwise the decision runs as [`Book::with`] does. Fails
    /// without the epoch raise in either sweep (the stale decision runs).
    #[test]
    fn a_sweep_or_a_deletion_in_progress_refuses_a_stale_decision() {
        let book = Book::default();
        let reg = goat2_reg();
        assert!(book.add(&reg).unwrap().is_none());
        let ran = |current: bool, _: &mut RegState| current;
        let epoch = book.epoch();
        assert_eq!(
            book.with_no_deletion_since(&reg, epoch, || false, ran),
            Some(true)
        );
        assert_eq!(book.with_no_deletion_since(&reg, epoch, || true, ran), None);
        assert_eq!(book.clear_invites(), 0);
        assert_eq!(
            book.with_no_deletion_since(&reg, epoch, || false, ran),
            None
        );
        let epoch = book.epoch();
        assert_eq!(book.revoke_all_clients(), (0, Vec::new()));
        assert_eq!(
            book.with_no_deletion_since(&reg, epoch, || false, ran),
            None
        );
        let epoch = book.epoch();
        assert_eq!(
            book.with_no_deletion_since(&reg, epoch, || false, ran),
            Some(true)
        );
    }
}
