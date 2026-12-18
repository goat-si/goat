//! Every call this part makes into a lane or part whose API is not on its base, behind one function each, named
//! after the Go function it stands for. This part calls no other account part (local, admission, joiner); it needs
//! two things P2-B keeps private, through [`super::port`]: the bound transitions of the invite book and the mesh
//! replacement. Until the integrator implements the port on `Membership` (one line here, see `port.rs`), they come
//! from [`super::Options::port`] (tests), and without either the ops that need them are not installed (D9).
//!
//! Owner: lane P2-G (account), part `codes`.

use std::sync::Arc;

use goat2_pen_store::mesh_file::MeshFile;

use super::port::{BoundBook, MembershipPort};
use crate::account::Account;

/// The error of a call whose port is not connected.
pub(crate) fn not_connected() -> String {
    "the membership lane is not connected to account part codes yet".into()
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

