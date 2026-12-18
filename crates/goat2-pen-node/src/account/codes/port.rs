//! What part `codes` needs from P2-B's membership that P2-B keeps private: the bound transitions of its invite book
//! and the replacement of the mesh, implemented here on P2-B's [`InviteBook`] and [`Membership`] (this module is the
//! only place both the traits and P2-B's crate-visible handles are in reach). [`super::seams::membership_port`]
//! answers [`super::Options::port`] when a test set one, else the membership handle of the account's hooks.
//!
//! The book side: [`InviteBook::hold`] takes the book's lock for one transition, and its commit attaches a bound
//! invite's end hook and fires the hooks and signals of the invites a transition cancelled; P2-B's `burn` fires a
//! bound invite's hook with [`Ended::Burned`].
//!
//! Secret contract (Go clears a cancelled invite's secret once `commitLocked` succeeded, `mesh/invites.go:458-493`;
//! `Invite.secret` is a plain `Vec` in `goat2-pen-store`, so the copies are wiped by whoever drops them). A
//! transition's `next` book is a copy with its own secrets. P2-B's `commitLocked` wipes `next` when its write fails
//! and the book it replaced when it succeeds (the new book keeps its own copies of the live secrets). The store's
//! `Offers::settle` does not wipe the secrets of the entries it settles: `goat2-pen-store` has no `zeroize`
//! dependency yet. The test book (`testport.rs`) follows the same contract.
//!
//! Owner: lane P2-G (account), part `codes`.

use std::sync::Arc;

use goat2_pen_store::mesh_file::MeshFile;
use goat2_pen_store::offers::Offers;

pub(crate) use crate::membership::EndHook;
use crate::membership::{InviteBook, Membership};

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

/// `Invites` under `iv.mu` for one bound transition (`mesh/bound.go:79-128`, `invites.go:362-495`).
impl BoundBook for InviteBook {
    fn transact(
        &self,
        clock: &dyn Fn() -> i64,
        f: &mut dyn FnMut(Txn<'_>) -> Result<Change, String>,
    ) -> Result<(), String> {
        let mut held = self.hold();
        let now = clock();
        let change = f(Txn {
            offers: held.offers(),
            retired: held.retired(),
            now,
        })?;
        match change {
            Change::Keep => Ok(()),
            Change::Save => held.save(now),
            Change::Commit {
                next,
                attach,
                cancelled,
            } => held.commit(now, next, attach, &cancelled),
        }
    }
}

/// `d.inviteBook()` and `d.replaceMesh(store, nil, name)` (`daemon.go`, `ops.go:279-352`).
impl MembershipPort for Membership {
    fn bound_book(&self) -> Arc<dyn BoundBook> {
        self.book()
    }

    fn replace_mesh(&self, store: MeshFile, name: &str) -> Result<(), String> {
        self.replace(store, None, name)
    }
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

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use goat2_pen_proto::mesh::bound::Subject;
    use goat2_pen_proto::mesh::record::CardBody;
    use goat2_pen_proto::wire::ChannelTag;
    use goat2_pen_store::Home;
    use goat2_pen_store::offers::{INVITE_BURNED, Invite};

    use super::*;
    use crate::membership::Ended;

    /// A bound invite whose waiter's hook was attached in the commit that made it hears its burn by a served join
    /// (`invites.go:205-209`: the burn closes `Signals.Burned`), once.
    #[test]
    fn a_burn_fires_the_end_hook_attached_with_the_bound_invite() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::open_dir_with(
            ChannelTag::Release,
            &dir.path().join("pen"),
            Some(dir.path()),
        )
        .unwrap();
        let book = InviteBook::load(&home).unwrap();
        let now = 1_700_000_000_000;
        let sub = Subject {
            sign_pub: "S".into(),
            noise_pub: "N".into(),
            name: "j".into(),
        };
        let heard = Arc::new(Mutex::new(Vec::new()));
        let h = Arc::clone(&heard);
        let hook: EndHook = Arc::new(move |e| h.lock().unwrap().push(e));
        book.transact(&|| now, &mut |t| {
            let mut next = t.offers.clone();
            next.by_id.push(Invite {
                id: "i1".into(),
                subject: Some(sub.clone()),
                mint_id: "m1".into(),
                secret: Some(vec![7; 32]),
                expires_at: now + 60_000,
                ..Invite::default()
            });
            Ok(Change::Commit {
                next,
                attach: Some(("i1".into(), Arc::clone(&hook))),
                cancelled: Vec::new(),
            })
        })
        .unwrap();
        let cb = CardBody {
            sign_pub: "S".into(),
            noise_pub: "N".into(),
            name: "j".into(),
            nonce: "n".into(),
            ..CardBody::default()
        };
        book.burn("i1", now, &cb, || now).unwrap();
        assert_eq!(*heard.lock().unwrap(), vec![Ended::Burned]);
        assert_eq!(book.state_of("i1", now), INVITE_BURNED);
    }
}
