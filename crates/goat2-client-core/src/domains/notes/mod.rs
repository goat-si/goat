//! Notes & Artifacts catalog, optimistic concurrency, filtering, and conflict resolution (`M1-H2`).
//!
//! Disjoint lane ownership: `M1-H2` owns `crates/goat2-client-core/src/domains/notes/**` and
//! `crates/goat2-client-ffi/src/domains_parity_ffi*`.

mod nfc;
mod outbox;
mod outbox_store;
mod path;
mod store;
mod types;
mod wire;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod wire_tests;

pub use nfc::to_nfc;
pub use outbox::{NoteOutboxEdit, NoteOutboxRow, NoteOutboxState};
pub use outbox_store::{
    MAX_CONFLICT_REMOTE_JSON_BYTES, NOTE_OUTBOX_KV_NAMESPACE, NoteOutbox, NoteOutboxError,
    NoteOutboxKv, REVOKED_ENVS_KV_NAMESPACE, RevokedEnvReason, RevokedEnvTombstone,
    check_outbox_id, note_outbox_kv_key,
};
pub use path::{
    NOTE_ATTACHMENTS_FOLDER, NOTE_FOLDER_MAX_UTF16, NOTE_PATH_MAX_UTF16, NotesWireError,
    canonical_note_folder, canonical_note_path, is_note_attachment_path, note_outbox_path,
    resolve_note_file_path,
};
pub use store::{MAX_NOTE_BODY_BYTES, MAX_NOTE_TITLE_CHARS, NotesStore};
pub use types::{
    NoteConflict, NoteConflictOutcome, NoteConflictResolution, NoteDraft, NoteFilter, NoteItemKind,
    NoteRecord, NotesChange, NotesChangeBatch, NotesDomainError,
};
pub use wire::{
    NOTE_HUB_BODY_MAX_BYTES, NoteStatus, NoteThreadRef, NoteWorkTarget, NoteWorkspaceStrategy,
    NoteWriteReply, NotesHubRequest, build_notes_hub_request, classify_note_write_reply,
    is_note_revision,
};
