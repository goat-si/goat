//! Memory scope browser (`shared` vs `bot`), fact/rule listing, search, and revision-checked mutations (`M1-H2`).
//!
//! Disjoint lane ownership: `M1-H2` owns `crates/goat2-client-core/src/domains/memory/**` and
//! `crates/goat2-client-ffi/src/domains_parity_ffi*`.

mod mutations;
mod store;
mod types;

#[cfg(test)]
mod tests;

pub use store::{MAX_MEMORY_CONTENT_BYTES, MAX_MUTATION_QUEUE, MemoryStore};
pub use types::{
    MemoryBucket, MemoryChange, MemoryChangeBatch, MemoryDomainError, MemoryEntry, MemoryEntryKind,
    MemoryMutationKind, MemoryMutationStatus, MemoryScope, MemorySearchState,
    PendingMemoryMutation,
};
