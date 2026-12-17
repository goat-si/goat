//! The pure parts of a mesh sync session (`pen/internal/mesh/sync.go`): the announced version, the epoch refusal and
//! the per-session record budget with the close codes Go uses. The session loops over a live link are P2-B's.

use super::lines::{CloseWith, Msg};
use super::set::{MAX_POOL, MAX_RECORDS, Merged, RecordSet};
use crate::wire::close_code;

/// What a v1.1 node announces in its sync hello.
pub const VERSION: &str = "1.1";
/// What a node announces for a mesh of the shared epoch (ADR-0026).
pub const VERSION_SHARED: &str = "2.0";

/// The most records one mesh session may carry.
pub const MAX_SESSION_RECORDS: usize = MAX_RECORDS + MAX_POOL;

/// `announce`: a set of the shared epoch announces [`VERSION_SHARED`] whatever `pen` says.
pub fn announce(s: &RecordSet, pen: &str) -> String {
    if s.shares {
        VERSION_SHARED.into()
    } else {
        pen.into()
    }
}

/// `own`: an empty set (joining) announces [`VERSION_SHARED`], else [`VERSION`].
pub fn own(s: &RecordSet) -> &'static str {
    if s.is_empty() {
        VERSION_SHARED
    } else {
        VERSION
    }
}

/// `refuseEpoch`: a set of the shared epoch closes 4509 unless the peer announced it.
pub fn refuse_epoch(s: &RecordSet, peer: &Msg) -> Result<(), CloseWith> {
    if s.shares && peer.pen != VERSION_SHARED {
        return Err(CloseWith(close_code::EPOCH));
    }
    Ok(())
}

/// `take`: merges one records line, cutting the session past [`MAX_SESSION_RECORDS`] (4400); a record refused for the
/// cap closes 4508. `on_merged` runs on the stored records (Go's `Merged` callback); its failure closes 4507.
pub fn take(
    s: &mut RecordSet,
    m: &Msg,
    received: &mut usize,
    on_merged: impl FnOnce(&[super::record::Record]) -> bool,
) -> Result<Merged, CloseWith> {
    let recs: Vec<_> = m.records.iter().flatten().flatten().cloned().collect();
    *received += m.records.as_ref().map_or(0, Vec::len);
    if *received > MAX_SESSION_RECORDS {
        return Err(CloseWith(close_code::CRYPTO));
    }
    let merged = s.merge(&recs);
    if !merged.added.is_empty() && !on_merged(&merged.added) {
        return Err(CloseWith(close_code::NOT_KEPT));
    }
    if merged.full {
        return Err(CloseWith(close_code::MESH_FULL));
    }
    Ok(merged)
}
