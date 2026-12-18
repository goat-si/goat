//! What part `codes` needs from P2-B's membership that P2-B keeps private, behind one function each, named after the Go
//! function it stands for: the bound transitions of the invite book and the mesh replacement, through
//! [`super::port`]. Calls into the other account parts go straight to their owners. Integrator hand-off: implement
//! [`MembershipPort`] on P2-B's `Membership` (the code in `port.rs`'s docs) and add it below; until then the port is
//! what [`super::Options::port`] holds (tests), and without it the ops that need it are not installed (D9).
//!
//! Owner: lane P2-G (account), part `codes`.

use std::sync::Arc;

use goat2_pen_store::mesh_file::MeshFile;

use super::port::{BoundBook, MembershipPort};
use crate::account::Account;

/// The error of a call while P2-B does not expose the port (see the module docs).
pub(crate) fn not_connected() -> String {
    "account: the membership lane does not expose its invite book to the account lane yet".into()
}

/// The membership port. Integrator: `.or_else(|| acct.hooks().membership().map(|m| Arc::clone(m) as Arc<dyn
/// MembershipPort>))`.
pub(crate) fn membership_port(acct: &Account) -> Option<Arc<dyn MembershipPort>> {
    acct.opts.codes.port.clone()
}

/// `d.inviteBook()` (`daemon.go`): `func (d *Daemon) inviteBook() *mesh.Invites`.
pub(crate) fn invite_book(acct: &Account) -> Result<Arc<dyn BoundBook>, String> {
    membership_port(acct)
        .map(|p| p.bound_book())
        .ok_or_else(not_connected)
}

/// `d.replaceMesh(store, nil, name)` (`ops.go:279`): `func (d *Daemon) replaceMesh(s *mesh.Store, relays []string,
/// name string) error`; the caller holds the admission lock.
pub(crate) fn replace_mesh(acct: &Account, store: MeshFile, name: &str) -> Result<(), String> {
    membership_port(acct)
        .ok_or_else(not_connected)?
        .replace_mesh(store, name)
}
