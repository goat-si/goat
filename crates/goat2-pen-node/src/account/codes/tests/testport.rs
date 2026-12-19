//! The ports of [`super::port`] for tests: a bound book over a scratch `offers.json` that does what the contract asks of
//! P2-B's `InviteBook` (lock, clock under it, `commitLocked` through the store, hooks), and a membership port whose
//! mesh replacement follows `replaceMesh`. With a membership lane beside it, the book reads `offers.json` before each
//! transition and reloads P2-B's live book after each commit, so P2-B's served joins see the bound invites (its burns
//! are written to the same file); a burn does not call this book's hooks.
//!
//! Owner: lane P2-G (account), part `codes` (tests only).

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, Weak};

use goat2_pen_store::Home;
use goat2_pen_store::mesh_file::MeshFile;
use goat2_pen_store::offers::{OFFERS_FILE, Offers};

use super::book::wipe_offers;
use super::port::{BoundBook, Change, EndHook, MembershipPort, Txn};
use crate::membership::{Ended, InviteBook, Membership};

struct State {
    offers: Offers,
    retired: bool,
    hooks: HashMap<String, EndHook>,
    /// The sweep epoch (P2-B's `InviteBook` keeps one).
    epoch: u64,
}

/// A bound book over `home`'s offers.json.
pub(crate) struct ScratchBook {
    home: Home,
    st: Mutex<State>,
    membership: Mutex<Weak<Membership>>,
}

impl ScratchBook {
    pub(crate) fn new(home: &Home) -> Arc<Self> {
        Arc::new(ScratchBook {
            home: home.clone(),
            st: Mutex::new(State {
                offers: home.load_offers().unwrap_or_default(),
                retired: false,
                hooks: HashMap::new(),
                epoch: 0,
            }),
            membership: Mutex::new(Weak::new()),
        })
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.st.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Follows `m`'s live book (see the module docs).
    pub(crate) fn follow(&self, m: &Arc<Membership>) {
        *self.membership.lock().unwrap() = Arc::downgrade(m);
    }

    fn following(&self) -> Option<Arc<Membership>> {
        self.membership.lock().unwrap().upgrade()
    }

    /// `Retire`.
    pub(crate) fn retire(&self) {
        self.lock().retired = true;
    }

    /// The book as it is.
    pub(crate) fn offers(&self) -> Offers {
        self.lock().offers.clone()
    }

    /// What a burn does to a waiter: calls the hook of `id`.
    #[cfg(unix)]
    pub(crate) fn fire_burned(&self, id: &str) {
        let h = self.lock().hooks.get(id).cloned();
        if let Some(h) = h {
            h(Ended::Burned);
        }
    }

    fn commit(
        &self,
        st: &mut State,
        now: i64,
        mut next: Offers,
        attach: Option<(String, EndHook)>,
        cancelled: &[String],
    ) -> Result<(), String> {
        let hooks: Vec<EndHook> = cancelled
            .iter()
            .filter_map(|id| st.hooks.get(id).cloned())
            .collect();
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
        st.hooks.retain(|id, _| live.contains(id));
        if let Some((id, h)) = attach {
            st.hooks.insert(id, h);
        }
        for h in hooks {
            h(Ended::Cancelled);
        }
        if let Some(m) = self.following()
            && !st.retired
        {
            m.set_book(Arc::new(InviteBook::load(&self.home)?));
        }
        Ok(())
    }
}

impl BoundBook for ScratchBook {
    fn transact(
        &self,
        clock: &dyn Fn() -> i64,
        f: &mut dyn FnMut(Txn<'_>) -> Result<Change, String>,
    ) -> Result<(), String> {
        self.transact_locked(self.lock(), clock, f)
    }

    fn sweep(
        &self,
        clock: &dyn Fn() -> i64,
        f: &mut dyn FnMut(Txn<'_>) -> Result<Change, String>,
    ) -> Result<(), String> {
        let mut st = self.lock();
        st.epoch = st.epoch.wrapping_add(1);
        self.transact_locked(st, clock, f)
    }

    fn epoch(&self) -> u64 {
        self.lock().epoch
    }
}

impl ScratchBook {
    fn transact_locked(
        &self,
        mut st: MutexGuard<'_, State>,
        clock: &dyn Fn() -> i64,
        f: &mut dyn FnMut(Txn<'_>) -> Result<Change, String>,
    ) -> Result<(), String> {
        if self.following().is_some() && !st.retired {
            st.offers = self.home.load_offers().map_err(|e| e.to_string())?;
        }
        let now = clock();
        let change = f(Txn {
            offers: &st.offers,
            retired: st.retired,
            now,
            epoch: st.epoch,
        })?;
        match change {
            Change::Keep => Ok(()),
            Change::Save => {
                let next = st.offers.clone();
                self.commit(&mut st, now, next, None, &[])
            }
            Change::Commit {
                next,
                attach,
                cancelled,
            } => self.commit(&mut st, now, next, attach, &cancelled),
        }
    }
}

/// The membership port for tests.
pub(crate) struct TestPort {
    pub(crate) book: Arc<ScratchBook>,
}

impl MembershipPort for TestPort {
    fn bound_book(&self) -> Arc<dyn BoundBook> {
        Arc::clone(&self.book) as Arc<dyn BoundBook>
    }

    /// `replaceMesh` as P2-B's `replace` does it (`ops.go:279-352`), without relays (a code join brings none), inside
    /// the account fence of the membership lane's account hooks when they are set (they refuse a replacement an
    /// account deletion overtook since `since`).
    fn replace_mesh(&self, store: MeshFile, name: &str, since: u64) -> Result<(), String> {
        let m = self
            .book
            .following()
            .ok_or("test port: no membership lane to replace the mesh of")?;
        let home = m.core().home().clone();
        let at = home.clone();
        let core = Arc::clone(m.core());
        let commit: Box<dyn FnOnce() -> Result<(), String> + '_> = Box::new(move || {
            at.remove(OFFERS_FILE).map_err(|e| e.to_string())?;
            core.replace_mesh(move |mf| {
                *mf = store;
                mf.adopt();
                Ok(())
            })
            .map(|_| ())
            .map_err(|e| e.to_string())
        });
        match m.account_hooks() {
            Some(h) => h.replace_mesh(since, commit),
            None => commit(),
        }?;
        m.swap_book(InviteBook::load(&home)?);
        m.core().update_config(|c| c.name = name.to_owned());
        m.save_config()
    }
}
