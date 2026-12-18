//! Thin UniFFI handle for `goat2_client_core::domains::notes::NotesStore`.

use std::sync::Arc;

use goat2_client_core::domains::notes::{
    NoteConflict, NoteConflictOutcome, NoteConflictResolution, NoteDraft, NoteFilter, NoteItemKind,
    NoteRecord, NotesChange, NotesChangeBatch, NotesStore,
};

use super::wake::{
    FfiParityDomain, FfiParityRpcRequest, FfiParityStoreError, ParityChangeListener,
    ParityStoreCell,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum FfiNoteConflictResolution {
    KeepLocal,
    KeepRemote,
    SaveAsCopy,
}

impl From<FfiNoteConflictResolution> for NoteConflictResolution {
    fn from(v: FfiNoteConflictResolution) -> Self {
        match v {
            FfiNoteConflictResolution::KeepLocal => Self::KeepLocal,
            FfiNoteConflictResolution::KeepRemote => Self::KeepRemote,
            FfiNoteConflictResolution::SaveAsCopy => Self::SaveAsCopy,
        }
    }
}

impl From<NoteConflictResolution> for FfiNoteConflictResolution {
    fn from(v: NoteConflictResolution) -> Self {
        match v {
            NoteConflictResolution::KeepLocal => Self::KeepLocal,
            NoteConflictResolution::KeepRemote => Self::KeepRemote,
            NoteConflictResolution::SaveAsCopy => Self::SaveAsCopy,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum FfiNoteItemKind {
    Note,
    Artifact,
}

impl From<FfiNoteItemKind> for NoteItemKind {
    fn from(v: FfiNoteItemKind) -> Self {
        match v {
            FfiNoteItemKind::Note => Self::Note,
            FfiNoteItemKind::Artifact => Self::Artifact,
        }
    }
}

impl From<NoteItemKind> for FfiNoteItemKind {
    fn from(v: NoteItemKind) -> Self {
        match v {
            NoteItemKind::Note => Self::Note,
            NoteItemKind::Artifact => Self::Artifact,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiNoteRecord {
    pub note_id: String,
    pub environment_id: String,
    pub kind: FfiNoteItemKind,
    pub title: String,
    pub body: String,
    pub tags: Vec<String>,
    pub pinned: bool,
    pub version: u64,
    pub updated_at_ms: u64,
    pub content_hash: Option<String>,
}

impl From<FfiNoteRecord> for NoteRecord {
    fn from(v: FfiNoteRecord) -> Self {
        Self {
            note_id: v.note_id,
            environment_id: v.environment_id,
            kind: v.kind.into(),
            title: v.title,
            body: v.body,
            tags: v.tags,
            pinned: v.pinned,
            version: v.version,
            updated_at_ms: v.updated_at_ms,
            content_hash: v.content_hash,
        }
    }
}

impl From<NoteRecord> for FfiNoteRecord {
    fn from(v: NoteRecord) -> Self {
        Self {
            note_id: v.note_id,
            environment_id: v.environment_id,
            kind: v.kind.into(),
            title: v.title,
            body: v.body,
            tags: v.tags,
            pinned: v.pinned,
            version: v.version,
            updated_at_ms: v.updated_at_ms,
            content_hash: v.content_hash,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiNoteDraft {
    pub note_id: String,
    pub base_version: u64,
    pub title: String,
    pub body: String,
    pub tags: Vec<String>,
    pub updated_at_ms: u64,
    pub dirty: bool,
}

impl From<NoteDraft> for FfiNoteDraft {
    fn from(v: NoteDraft) -> Self {
        Self {
            note_id: v.note_id,
            base_version: v.base_version,
            title: v.title,
            body: v.body,
            tags: v.tags,
            updated_at_ms: v.updated_at_ms,
            dirty: v.dirty,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiNoteConflict {
    pub note_id: String,
    pub base_version: u64,
    pub remote_version: u64,
    pub local_title: String,
    pub local_body: String,
    pub local_tags: Vec<String>,
    pub remote_title: String,
    pub remote_body: String,
    pub remote_tags: Vec<String>,
}

impl From<NoteConflict> for FfiNoteConflict {
    fn from(v: NoteConflict) -> Self {
        Self {
            note_id: v.note_id,
            base_version: v.base_version,
            remote_version: v.remote_version,
            local_title: v.local_title,
            local_body: v.local_body,
            local_tags: v.local_tags,
            remote_title: v.remote_title,
            remote_body: v.remote_body,
            remote_tags: v.remote_tags,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiNoteFilter {
    pub query: String,
    pub required_tags: Vec<String>,
    pub kind: Option<FfiNoteItemKind>,
    pub pinned_only: bool,
}

impl From<FfiNoteFilter> for NoteFilter {
    fn from(v: FfiNoteFilter) -> Self {
        Self {
            query: v.query,
            required_tags: v.required_tags,
            kind: v.kind.map(Into::into),
            pinned_only: v.pinned_only,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiNoteConflictOutcome {
    pub note_id: String,
    pub resolution: FfiNoteConflictResolution,
    pub request: Option<FfiParityRpcRequest>,
    pub copy_title: Option<String>,
}

impl From<NoteConflictOutcome> for FfiNoteConflictOutcome {
    fn from(v: NoteConflictOutcome) -> Self {
        Self {
            note_id: v.note_id,
            resolution: v.resolution.into(),
            request: v.request.map(Into::into),
            copy_title: v.copy_title,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum FfiNotesChange {
    CatalogHydrated {
        note_count: u64,
        conflict_count: u64,
    },
    NoteUpserted {
        note_id: String,
        version: u64,
    },
    NoteDeleted {
        note_id: String,
    },
    DraftUpdated {
        note_id: String,
        base_version: u64,
        dirty: bool,
    },
    ConflictDetected {
        note_id: String,
        base_version: u64,
        remote_version: u64,
    },
    ConflictResolved {
        note_id: String,
        resolution: FfiNoteConflictResolution,
    },
    FilterUpdated {
        matched_count: u64,
    },
}

impl From<NotesChange> for FfiNotesChange {
    fn from(v: NotesChange) -> Self {
        match v {
            NotesChange::CatalogHydrated {
                note_count,
                conflict_count,
            } => Self::CatalogHydrated {
                note_count,
                conflict_count,
            },
            NotesChange::NoteUpserted { note_id, version } => {
                Self::NoteUpserted { note_id, version }
            }
            NotesChange::NoteDeleted { note_id } => Self::NoteDeleted { note_id },
            NotesChange::DraftUpdated {
                note_id,
                base_version,
                dirty,
            } => Self::DraftUpdated {
                note_id,
                base_version,
                dirty,
            },
            NotesChange::ConflictDetected {
                note_id,
                base_version,
                remote_version,
            } => Self::ConflictDetected {
                note_id,
                base_version,
                remote_version,
            },
            NotesChange::ConflictResolved {
                note_id,
                resolution,
            } => Self::ConflictResolved {
                note_id,
                resolution: resolution.into(),
            },
            NotesChange::FilterUpdated { matched_count } => Self::FilterUpdated { matched_count },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiNotesChangeBatch {
    pub from_revision: u64,
    pub revision: u64,
    pub changes: Vec<FfiNotesChange>,
    pub has_more: bool,
}

impl From<NotesChangeBatch> for FfiNotesChangeBatch {
    fn from(v: NotesChangeBatch) -> Self {
        Self {
            from_revision: v.from_revision,
            revision: v.revision,
            changes: v.changes.into_iter().map(Into::into).collect(),
            has_more: v.has_more,
        }
    }
}

/// Thread-safe UniFFI facade over [`NotesStore`] with lock-safe wake signaling.
#[derive(uniffi::Object)]
pub struct NotesStoreHandle {
    cell: ParityStoreCell<NotesStore>,
}

fn meta(store: &NotesStore) -> (u64, u64) {
    (store.revision(), store.pending_changes())
}

#[uniffi::export]
impl NotesStoreHandle {
    #[uniffi::constructor]
    pub fn new(environment_id: String) -> Arc<Self> {
        Arc::new(Self {
            cell: ParityStoreCell::new(FfiParityDomain::Notes, NotesStore::new(environment_id)),
        })
    }

    pub fn hydrate_catalog(&self, records: Vec<FfiNoteRecord>) -> Result<(), FfiParityStoreError> {
        let converted: Vec<NoteRecord> = records.into_iter().map(Into::into).collect();
        self.cell
            .mutate(|store| store.hydrate_catalog(converted), meta)?
            .map_err(Into::into)
    }

    pub fn upsert_remote_note(&self, record: FfiNoteRecord) -> Result<(), FfiParityStoreError> {
        self.cell
            .mutate(|store| store.upsert_remote_note(record.into()), meta)?
            .map_err(Into::into)
    }

    pub fn remove_remote_note(&self, note_id: String) -> Result<bool, FfiParityStoreError> {
        self.cell
            .mutate(|store| store.remove_remote_note(&note_id), meta)
    }

    pub fn edit_draft(
        &self,
        note_id: String,
        title: String,
        body: String,
        tags: Vec<String>,
        now_ms: u64,
    ) -> Result<FfiNoteDraft, FfiParityStoreError> {
        self.cell
            .mutate(
                |store| store.edit_draft(&note_id, title, body, tags, now_ms),
                meta,
            )?
            .map(Into::into)
            .map_err(Into::into)
    }

    pub fn discard_draft(&self, note_id: String) -> Result<bool, FfiParityStoreError> {
        self.cell
            .mutate(|store| store.discard_draft(&note_id), meta)
    }

    pub fn build_create_request(
        &self,
        kind: FfiNoteItemKind,
        title: String,
        body: String,
        tags: Vec<String>,
    ) -> Result<FfiParityRpcRequest, FfiParityStoreError> {
        self.cell
            .read(|store| store.build_create_request(kind.into(), &title, &body, &tags))?
            .map(Into::into)
            .map_err(Into::into)
    }

    pub fn build_save_request(
        &self,
        note_id: String,
        expected_version: u64,
        title: String,
        body: String,
        tags: Vec<String>,
    ) -> Result<FfiParityRpcRequest, FfiParityStoreError> {
        self.cell
            .read(|store| {
                store.build_save_request(&note_id, expected_version, &title, &body, &tags)
            })?
            .map(Into::into)
            .map_err(Into::into)
    }

    pub fn build_save_draft_request(
        &self,
        note_id: String,
    ) -> Result<FfiParityRpcRequest, FfiParityStoreError> {
        self.cell
            .read(|store| store.build_save_draft_request(&note_id))?
            .map(Into::into)
            .map_err(Into::into)
    }

    pub fn resolve_conflict(
        &self,
        note_id: String,
        strategy: FfiNoteConflictResolution,
        now_ms: u64,
    ) -> Result<FfiNoteConflictOutcome, FfiParityStoreError> {
        self.cell
            .mutate(
                |store| store.resolve_conflict(&note_id, strategy.into(), now_ms),
                meta,
            )?
            .map(Into::into)
            .map_err(Into::into)
    }

    pub fn active_conflicts(&self) -> Result<Vec<FfiNoteConflict>, FfiParityStoreError> {
        self.cell.read(|store| {
            store
                .active_conflicts()
                .into_iter()
                .map(Into::into)
                .collect()
        })
    }

    pub fn set_filter(&self, filter: FfiNoteFilter) -> Result<(), FfiParityStoreError> {
        self.cell
            .mutate(|store| store.set_filter(filter.into()), meta)
    }

    pub fn filtered_notes(&self) -> Result<Vec<FfiNoteRecord>, FfiParityStoreError> {
        self.cell
            .read(|store| store.filtered_notes().into_iter().map(Into::into).collect())
    }

    pub fn all_tags(&self) -> Result<Vec<String>, FfiParityStoreError> {
        self.cell.read(NotesStore::all_tags)
    }

    pub fn subscribe(
        &self,
        listener: Arc<dyn ParityChangeListener>,
    ) -> Result<u64, FfiParityStoreError> {
        self.cell.subscribe(listener, meta)
    }

    pub fn unsubscribe(&self, id: u64) -> Result<bool, FfiParityStoreError> {
        self.cell.unsubscribe(id, meta)
    }

    pub fn drain_changes(
        &self,
        byte_budget: u64,
    ) -> Result<FfiNotesChangeBatch, FfiParityStoreError> {
        self.cell.drain(byte_budget, |store, budget| {
            store.drain_changes(budget).into()
        })
    }

    pub fn listener_failures(&self) -> u64 {
        self.cell.listener_failures()
    }
}
