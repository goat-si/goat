//! GOAT 2 host: speech (live dictation relay, model downloads, backend fallback). Moved out of
//! `crates/goat2-host/src/speech` (PART_HOT Wave 1a, `docs/structure/41_host_crates.md`); goat2-host
//! re-exports it at its old path, so `goat2_host::speech::...` keeps resolving.

pub(crate) use goat2_host_kit::{auth, http_guard};

mod speech;
pub use speech::*;

// Linked so its isolation runs before the tests: the vault stays out of the system keyring.
#[cfg(test)]
use goat2_host_testkit as _;
