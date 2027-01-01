//! GOAT 2 host: thread search (the `search.sqlite` index, its backfill, GOAT v1's matching rules,
//! the indexing store wrapper and the federated fan-out over peers), moved out of goat2-host
//! (PART_HOT Wave 1c, `docs/structure/41_host_crates.md`). goat2-host re-exports it at
//! `goat2_host::search` and keeps the glue that needs the host there: the `search_threads`
//! WebSocket frame (`search/ws.rs`), the `impl Host` entry points and the Pen-backed peer client.
//!
//! The module keeps its folder (`src/search/`) so every moved file is a git rename.

// Linked so its isolation runs before the tests.
#[cfg(test)]
use goat2_host_testkit as _;

pub mod repo_map;
mod search;

pub use search::*;

// The old in-crate path `crate::store::...` keeps resolving.
pub(crate) use goat2_host_store as store;
// The engine fixtures (`engine::fake::assistant_item`) the moved tests build answers with.
#[cfg(test)]
pub(crate) use goat2_host_engines::engine;
