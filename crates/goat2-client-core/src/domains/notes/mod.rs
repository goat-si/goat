//! Notes & Artifacts catalog, optimistic concurrency, filtering, and conflict resolution (`M1-H2`).
//!
//! Disjoint lane ownership: `M1-H2` owns `crates/goat2-client-core/src/domains/notes/**` and
//! `crates/goat2-client-ffi/src/domains_parity_ffi*`.

mod store;
mod types;

#[cfg(test)]
mod tests;

pub use store::{MAX_NOTE_BODY_BYTES, MAX_NOTE_TITLE_CHARS, NotesStore};
pub use types::{
    NoteConflict, NoteConflictOutcome, NoteConflictResolution, NoteDraft, NoteFilter, NoteItemKind,
    NoteRecord, NotesChange, NotesChangeBatch, NotesDomainError,
};
