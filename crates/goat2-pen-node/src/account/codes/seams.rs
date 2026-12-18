//! What part `codes` needs from P2-B's membership that P2-B keeps private, behind one function each, named after the Go
//! function it stands for: the bound transitions of the invite book and the mesh replacement, through
//! [`super::port`]. Calls into the other account parts go straight to their owners. The port is what
//! [`super::Options::port`] holds (tests), else P2-B's `Membership` from the account's hooks; without either the ops
//! that need it are not installed (D9).
//!
//! Owner: lane P2-G (account), part `codes`.

use std::sync::Arc;

use goat2_pen_store::mesh_file::MeshFile;

use super::port::{BoundBook, MembershipPort};
use crate::account::Account;

/// The error of a call on a node without the membership lane's handle (see the module docs).
pub(crate) fn not_connected() -> String {
    "account: the membership lane does not expose its invite book to the account lane yet".into()
}

/// The membership port: a test's [`super::Options::port`], else the membership lane's handle.
pub(crate) fn membership_port(acct: &Account) -> Option<Arc<dyn MembershipPort>> {
    acct.opts.codes.port.clone().or_else(|| {
        acct.hooks()
            .membership()
            .map(|m| Arc::clone(m) as Arc<dyn MembershipPort>)
    })
}

/// `d.inviteBook()` (`daemon.go`): `func (d *Daemon) inviteBook() *mesh.Invites`.
pub(crate) fn invite_book(acct: &Account) -> Result<Arc<dyn BoundBook>, String> {
    membership_port(acct)
        .map(|p| p.bound_book())
        .ok_or_else(not_connected)
}

/// `d.replaceMesh(store, nil, name)` (`ops.go:279`): `func (d *Daemon) replaceMesh(s *mesh.Store, relays []string,
/// name string) error`; the caller holds the admission lock. `since` is the account deletion count the join read
/// when it started ([`Account::deletion_epoch`]): refused when a deletion runs or began since.
pub(crate) fn replace_mesh(
    acct: &Account,
    store: MeshFile,
    name: &str,
    since: u64,
) -> Result<(), String> {
    membership_port(acct)
        .ok_or_else(not_connected)?
        .replace_mesh(store, name, since)
}
