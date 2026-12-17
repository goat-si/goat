//! Signed mesh records and cards, canonical order, the replayed view, shared epoch, counters, prev links and forks.
//!
//! Owner: lane P1-B (store + mesh). Ports: `pen/internal/mesh` (`record.go`, `view.go`, `lines.go`, `check.go`,
//! `lineage.go`, `owner.go`, `shares.go`, `bound.go`, `sync.go`, and the in-memory half of `store.go`).
//!
//! The files under `mesh.json` and `offers.json` live in `goat2-pen-store`; this module holds the pure record logic.
//! Go is the oracle: `crates/goat2-pen-proto/tests/mesh_*.rs` replay Go-written vectors byte for byte.

pub mod b64;
pub mod bound;
pub mod check;
pub(crate) mod gourl;
pub mod lineage;
pub mod lines;
pub mod owner;
pub mod record;
pub mod set;
pub mod shares;
pub mod sync;
pub mod view;

pub use record::{Account, Body, Card, CardBody, LoginKey, MeshError, Record, RecordFields};
pub use set::RecordSet;
pub use view::{Member, View};

/// D7a's mesh predicate: a view that binds an account or has a lock-on record in force. The fail-closed default lock
/// (`View::locked` with no lock-on record) is not a lock a home holds.
pub fn binds_account_or_locks(v: &View) -> bool {
    v.account.is_some() || v.explicit_lock
}
