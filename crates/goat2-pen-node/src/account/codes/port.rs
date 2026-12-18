//! What part `codes` needs from P2-B's membership that P2-B keeps private: the bound transitions of its invite book
//! and the replacement of the mesh. The integrator implements both ports on P2-B's types (hand-off below and in the
//! P2-G devlog); until then [`super::seams::membership_port`] answers what [`super::Options::port`] holds (tests).
//!
//! Hand-off (mechanical, `membership/book.rs` and `membership/join.rs`):
//!
//! ```text
//! // book.rs: State gains `hooks: HashMap<String, EndHook>`; commit() retains hooks exactly as it retains signals;
//! // burn(), where it fires Ended::Burned on success, also calls `hooks.get(id)` with Ended::Burned.
//! impl BoundBook for InviteBook {
//!     fn transact(&self, clock, f) -> Result<(), String> {
//!         let mut st = self.lock();
//!         let now = clock();
//!         let change = f(Txn { offers: &st.offers, retired: st.retired, now })?;
//!         match change {
//!             Change::Keep => Ok(()),
//!             Change::Save => self.save(&mut st, now),
//!             Change::Commit { next, attach, cancelled } => {
//!                 let sigs: Vec<_> = cancelled.iter().filter_map(|id| st.signals.get(id).cloned()).collect();
//!                 let hooks: Vec<_> = cancelled.iter().filter_map(|id| st.hooks.get(id).cloned()).collect();
//!                 // Secrets (mesh/invites.go:458-493), see "Secret contract" below.
//!                 self.commit(&mut st, now, next)?;
//!                 if let Some((id, h)) = attach { st.hooks.insert(id, h); }
//!                 for s in sigs { s.fire(Ended::Cancelled); }
//!                 for h in hooks { h(Ended::Cancelled); }
//!                 Ok(())
//!             }
//!         }
//!     }
//! }
//! // join.rs (beside `replace`):
//! impl MembershipPort for Membership {
//!     fn bound_book(&self) -> Arc<dyn BoundBook> { self.book() }
//!     fn replace_mesh(&self, store: MeshFile, name: &str) -> Result<(), String> { self.replace(store, None, name) }
//! }
//! // codes/seams.rs membership_port: acct.hooks().membership().map(|m| Arc::clone(m) as Arc<dyn MembershipPort>)
//! ```
//!
//! Secret contract (Go clears a cancelled invite's secret once `commitLocked` succeeded; `Invite.secret` is a plain
//! `Vec` in `goat2-pen-store`, so the copies are wiped by whoever drops them). A transition's `next` book is a copy
//! with its own secrets. P2-B's `commitLocked` therefore wipes `next` with [`super::book::wipe_offers`] when its write
//! fails, and wipes the book it replaced the same way when it succeeds (the new book keeps its own copies of the live
//! secrets). The store's `Offers::settle` should wipe the secret of each entry it settles. The test book
//! (`testport.rs`) does the first two.
//!
//! Owner: lane P2-G (account), part `codes`.

use std::sync::Arc;

use goat2_pen_store::mesh_file::MeshFile;
use goat2_pen_store::offers::Offers;

use crate::membership::Ended;

/// Called once, under the book's lock, with what ended a live invite its maker waits on (Go closes
/// `Signals.Burned` or `Signals.Cancelled` there, `invites.go:205-209`).
pub(crate) type EndHook = Arc<dyn Fn(Ended) + Send + Sync>;

/// A hook in a `Debug` print.
struct Hook;

impl std::fmt::Debug for Hook {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("EndHook")
    }
}

/// The book as one transition sees it, under the book's lock.
pub(crate) struct Txn<'a> {
    /// The book (entries and fences) as it is.
    pub(crate) offers: &'a Offers,
    /// `retired`: the node's mesh was replaced; this book writes nothing more.
    pub(crate) retired: bool,
    /// The clock, read under the lock.
    pub(crate) now: i64,
}

/// What a transition asks the book to do before the lock is released.
#[allow(dead_code)] // read by the port's implementations: P2-B's InviteBook once integrated, the tests' scratch book
pub(crate) enum Change {
    /// Nothing.
    Keep,
    /// `saveLocked(now)`: commit the book as it is (expired entries settle).
    Save,
    /// `commitLocked(now, next)`: settle and write `next` (unless retired) and make it the book; a failed write
    /// changes nothing and is the transition's error. On success, `attach` is attached to its invite (after the
    /// commit, so the retain of live invites keeps it) and the signals and hooks of `cancelled` (looked up before the
    /// commit) fire `Ended::Cancelled`.
    Commit {
        next: Offers,
        attach: Option<(String, EndHook)>,
        cancelled: Vec<String>,
    },
}

impl std::fmt::Debug for Change {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Change::Keep => f.write_str("Keep"),
            Change::Save => f.write_str("Save"),
            Change::Commit {
                next,
                attach,
                cancelled,
            } => f
                .debug_struct("Commit")
                .field("next", next)
                .field("attach", &attach.as_ref().map(|(id, _)| (id, Hook)))
                .field("cancelled", cancelled)
                .finish(),
        }
    }
}

/// P2-B's `InviteBook` for bound invites.
pub(crate) trait BoundBook: Send + Sync {
    /// One transition: takes the book's lock, reads `clock()` under it, runs `f` once, carries out the [`Change`]
    /// it returns (or nothing on its error, which is returned) and only then releases the lock. Lock order: the core's
    /// mesh writer (taken by [`super::status`]) before the book, the book before the state folder's lock.
    fn transact(
        &self,
        clock: &dyn Fn() -> i64,
        f: &mut dyn FnMut(Txn<'_>) -> Result<Change, String>,
    ) -> Result<(), String>;
}

/// P2-B's `Membership` for this part.
pub(crate) trait MembershipPort: Send + Sync {
    /// `d.inviteBook()`: the live book (it is replaced with the mesh).
    fn bound_book(&self) -> Arc<dyn BoundBook>;
    /// `replaceMesh(store, nil, name)` (`ops.go:279-352`); the caller holds the admission lock.
    fn replace_mesh(&self, store: MeshFile, name: &str) -> Result<(), String>;
}

/// Runs one transition that also returns a value.
pub(crate) fn run<T>(
    book: &dyn BoundBook,
    clock: &dyn Fn() -> i64,
    mut f: impl FnMut(&Txn<'_>) -> Result<(T, Change), String>,
) -> Result<T, String> {
    let mut out = None;
    book.transact(clock, &mut |t| {
        let (v, change) = f(&t)?;
        out = Some(v);
        Ok(change)
    })?;
    out.ok_or_else(|| "invite book: the transition did not run".to_owned())
}
