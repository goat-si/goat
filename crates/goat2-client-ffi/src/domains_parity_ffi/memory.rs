//! Thin UniFFI handle for `goat2_client_core::domains::memory::MemoryStore`.

use std::sync::Arc;

use goat2_client_core::domains::memory::{
    MemoryBucket, MemoryChange, MemoryChangeBatch, MemoryEntry, MemoryEntryKind,
    MemoryMutationKind, MemoryMutationStatus, MemoryScope, MemorySearchState, MemoryStore,
    PendingMemoryMutation,
};

use super::wake::{FfiParityDomain, FfiParityStoreError, ParityChangeListener, ParityStoreCell};
use crate::rpc_ffi::FfiRpcRequestSpec;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum FfiMemoryScope {
    Workspace,
    Personal,
    All,
}

impl From<FfiMemoryScope> for MemoryScope {
    fn from(v: FfiMemoryScope) -> Self {
        match v {
            FfiMemoryScope::Workspace => Self::Workspace,
            FfiMemoryScope::Personal => Self::Personal,
            FfiMemoryScope::All => Self::All,
        }
    }
}

impl From<MemoryScope> for FfiMemoryScope {
    fn from(v: MemoryScope) -> Self {
        match v {
            MemoryScope::Workspace => Self::Workspace,
            MemoryScope::Personal => Self::Personal,
            MemoryScope::All => Self::All,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum FfiMemoryBucket {
    Shared,
    Bot { bot_id: String },
}

impl From<FfiMemoryBucket> for MemoryBucket {
    fn from(v: FfiMemoryBucket) -> Self {
        match v {
            FfiMemoryBucket::Shared => Self::Shared,
            FfiMemoryBucket::Bot { bot_id } => Self::Bot { bot_id },
        }
    }
}

impl From<MemoryBucket> for FfiMemoryBucket {
    fn from(v: MemoryBucket) -> Self {
        match v {
            MemoryBucket::Shared => Self::Shared,
            MemoryBucket::Bot { bot_id } => Self::Bot { bot_id },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum FfiMemoryEntryKind {
    Fact,
    Rule,
    Preference,
    Episode,
}

impl From<FfiMemoryEntryKind> for MemoryEntryKind {
    fn from(v: FfiMemoryEntryKind) -> Self {
        match v {
            FfiMemoryEntryKind::Fact => Self::Fact,
            FfiMemoryEntryKind::Rule => Self::Rule,
            FfiMemoryEntryKind::Preference => Self::Preference,
            FfiMemoryEntryKind::Episode => Self::Episode,
        }
    }
}

impl From<MemoryEntryKind> for FfiMemoryEntryKind {
    fn from(v: MemoryEntryKind) -> Self {
        match v {
            MemoryEntryKind::Fact => Self::Fact,
            MemoryEntryKind::Rule => Self::Rule,
            MemoryEntryKind::Preference => Self::Preference,
            MemoryEntryKind::Episode => Self::Episode,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiMemoryEntry {
    pub entry_id: String,
    pub environment_id: String,
    pub bucket: FfiMemoryBucket,
    pub scope: FfiMemoryScope,
    pub kind: FfiMemoryEntryKind,
    pub title: String,
    pub content: String,
    pub tags: Vec<String>,
    pub revision: String,
    pub updated_at_ms: u64,
    pub read_only: bool,
}

impl From<FfiMemoryEntry> for MemoryEntry {
    fn from(v: FfiMemoryEntry) -> Self {
        Self {
            entry_id: v.entry_id,
            environment_id: v.environment_id,
            bucket: v.bucket.into(),
            scope: v.scope.into(),
            kind: v.kind.into(),
            title: v.title,
            content: v.content,
            tags: v.tags,
            revision: v.revision,
            updated_at_ms: v.updated_at_ms,
            read_only: v.read_only,
        }
    }
}

impl From<MemoryEntry> for FfiMemoryEntry {
    fn from(v: MemoryEntry) -> Self {
        Self {
            entry_id: v.entry_id,
            environment_id: v.environment_id,
            bucket: v.bucket.into(),
            scope: v.scope.into(),
            kind: v.kind.into(),
            title: v.title,
            content: v.content,
            tags: v.tags,
            revision: v.revision,
            updated_at_ms: v.updated_at_ms,
            read_only: v.read_only,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiMemorySearchState {
    pub bucket_filter: Option<FfiMemoryBucket>,
    pub scope: FfiMemoryScope,
    pub kind_filter: Option<FfiMemoryEntryKind>,
    pub query: String,
    pub incomplete: bool,
    pub incomplete_reason: Option<String>,
}

impl From<MemorySearchState> for FfiMemorySearchState {
    fn from(v: MemorySearchState) -> Self {
        Self {
            bucket_filter: v.bucket_filter.map(Into::into),
            scope: v.scope.into(),
            kind_filter: v.kind_filter.map(Into::into),
            query: v.query,
            incomplete: v.incomplete,
            incomplete_reason: v.incomplete_reason,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum FfiMemoryMutationKind {
    Edit {
        title: String,
        content: String,
        tags: Vec<String>,
    },
    Delete {
        reason: Option<String>,
    },
}

impl From<MemoryMutationKind> for FfiMemoryMutationKind {
    fn from(v: MemoryMutationKind) -> Self {
        match v {
            MemoryMutationKind::Edit {
                title,
                content,
                tags,
            } => Self::Edit {
                title,
                content,
                tags,
            },
            MemoryMutationKind::Delete { reason } => Self::Delete { reason },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum FfiMemoryMutationStatus {
    Queued,
    InFlight,
    Committed,
    Conflict { actual_revision: String },
    Failed { reason: String },
    Cancelled,
}

impl From<MemoryMutationStatus> for FfiMemoryMutationStatus {
    fn from(v: MemoryMutationStatus) -> Self {
        match v {
            MemoryMutationStatus::Queued => Self::Queued,
            MemoryMutationStatus::InFlight => Self::InFlight,
            MemoryMutationStatus::Committed => Self::Committed,
            MemoryMutationStatus::Conflict { actual_revision } => {
                Self::Conflict { actual_revision }
            }
            MemoryMutationStatus::Failed { reason } => Self::Failed { reason },
            MemoryMutationStatus::Cancelled => Self::Cancelled,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiPendingMemoryMutation {
    pub mutation_id: String,
    pub entry_id: String,
    pub target_bucket: FfiMemoryBucket,
    pub target_scope: FfiMemoryScope,
    pub expected_revision: String,
    pub kind: FfiMemoryMutationKind,
    pub status: FfiMemoryMutationStatus,
    pub request: FfiRpcRequestSpec,
    pub queued_at_ms: u64,
}

impl From<PendingMemoryMutation> for FfiPendingMemoryMutation {
    fn from(v: PendingMemoryMutation) -> Self {
        Self {
            mutation_id: v.mutation_id,
            entry_id: v.entry_id,
            target_bucket: v.target_bucket.into(),
            target_scope: v.target_scope.into(),
            expected_revision: v.expected_revision,
            kind: v.kind.into(),
            status: v.status.into(),
            request: v.request.into(),
            queued_at_ms: v.queued_at_ms,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum FfiMemoryChange {
    EntriesHydrated {
        entry_count: u64,
        incomplete: bool,
    },
    EntryUpserted {
        entry_id: String,
        revision: String,
    },
    EntryRemoved {
        entry_id: String,
    },
    SearchStateUpdated {
        matched_count: u64,
        incomplete: bool,
    },
    MutationQueued {
        mutation_id: String,
        entry_id: String,
    },
    MutationUpdated {
        mutation_id: String,
        entry_id: String,
        status: FfiMemoryMutationStatus,
    },
}

impl From<MemoryChange> for FfiMemoryChange {
    fn from(v: MemoryChange) -> Self {
        match v {
            MemoryChange::EntriesHydrated {
                entry_count,
                incomplete,
            } => Self::EntriesHydrated {
                entry_count,
                incomplete,
            },
            MemoryChange::EntryUpserted { entry_id, revision } => {
                Self::EntryUpserted { entry_id, revision }
            }
            MemoryChange::EntryRemoved { entry_id } => Self::EntryRemoved { entry_id },
            MemoryChange::SearchStateUpdated {
                matched_count,
                incomplete,
            } => Self::SearchStateUpdated {
                matched_count,
                incomplete,
            },
            MemoryChange::MutationQueued {
                mutation_id,
                entry_id,
            } => Self::MutationQueued {
                mutation_id,
                entry_id,
            },
            MemoryChange::MutationUpdated {
                mutation_id,
                entry_id,
                status,
            } => Self::MutationUpdated {
                mutation_id,
                entry_id,
                status: status.into(),
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiMemoryChangeBatch {
    pub from_revision: u64,
    pub revision: u64,
    pub changes: Vec<FfiMemoryChange>,
    pub has_more: bool,
}

impl From<MemoryChangeBatch> for FfiMemoryChangeBatch {
    fn from(v: MemoryChangeBatch) -> Self {
        Self {
            from_revision: v.from_revision,
            revision: v.revision,
            changes: v.changes.into_iter().map(Into::into).collect(),
            has_more: v.has_more,
        }
    }
}

/// Thread-safe UniFFI facade over [`MemoryStore`] with lock-safe wake signaling.
#[derive(uniffi::Object)]
pub struct MemoryStoreHandle {
    cell: ParityStoreCell<MemoryStore>,
}

fn meta(store: &MemoryStore) -> (u64, u64) {
    (store.revision(), store.pending_changes())
}

#[uniffi::export]
impl MemoryStoreHandle {
    #[uniffi::constructor]
    pub fn new(environment_id: String) -> Arc<Self> {
        Arc::new(Self {
            cell: ParityStoreCell::new(FfiParityDomain::Memory, MemoryStore::new(environment_id)),
        })
    }

    pub fn hydrate_entries(
        &self,
        entries: Vec<FfiMemoryEntry>,
        incomplete: bool,
        incomplete_reason: Option<String>,
    ) -> Result<(), FfiParityStoreError> {
        let converted: Vec<MemoryEntry> = entries.into_iter().map(Into::into).collect();
        self.cell
            .mutate(
                |store| store.hydrate_entries(converted, incomplete, incomplete_reason),
                meta,
            )?
            .map_err(Into::into)
    }

    pub fn upsert_remote_entry(&self, entry: FfiMemoryEntry) -> Result<(), FfiParityStoreError> {
        self.cell
            .mutate(|store| store.upsert_remote_entry(entry.into()), meta)?
            .map_err(Into::into)
    }

    pub fn set_search_state(
        &self,
        bucket_filter: Option<FfiMemoryBucket>,
        scope: FfiMemoryScope,
        kind_filter: Option<FfiMemoryEntryKind>,
        query: String,
    ) -> Result<(), FfiParityStoreError> {
        self.cell
            .mutate(
                |store| {
                    store.set_search_state(
                        bucket_filter.map(Into::into),
                        scope.into(),
                        kind_filter.map(Into::into),
                        query,
                    )
                },
                meta,
            )?
            .map_err(Into::into)
    }

    pub fn list_entries(&self) -> Result<Vec<FfiMemoryEntry>, FfiParityStoreError> {
        self.cell
            .read(|store| store.list_entries().into_iter().map(Into::into).collect())
    }

    pub fn known_bot_ids(&self) -> Result<Vec<String>, FfiParityStoreError> {
        self.cell.read(MemoryStore::known_bot_ids)
    }

    pub fn queue_edit(
        &self,
        entry_id: String,
        expected_revision: String,
        new_title: String,
        new_content: String,
        new_tags: Vec<String>,
        now_ms: u64,
    ) -> Result<FfiPendingMemoryMutation, FfiParityStoreError> {
        self.cell
            .mutate(
                |store| {
                    store.queue_edit(
                        &entry_id,
                        &expected_revision,
                        new_title,
                        new_content,
                        new_tags,
                        now_ms,
                    )
                },
                meta,
            )?
            .map(Into::into)
            .map_err(Into::into)
    }

    pub fn queue_delete(
        &self,
        entry_id: String,
        expected_revision: String,
        reason: Option<String>,
        now_ms: u64,
    ) -> Result<FfiPendingMemoryMutation, FfiParityStoreError> {
        self.cell
            .mutate(
                |store| store.queue_delete(&entry_id, &expected_revision, reason, now_ms),
                meta,
            )?
            .map(Into::into)
            .map_err(Into::into)
    }

    pub fn mark_mutation_in_flight(&self, mutation_id: String) -> Result<(), FfiParityStoreError> {
        self.cell
            .mutate(|store| store.mark_mutation_in_flight(&mutation_id), meta)?
            .map_err(Into::into)
    }

    pub fn ack_mutation(
        &self,
        mutation_id: String,
        new_revision: Option<String>,
        committed_at_ms: u64,
    ) -> Result<(), FfiParityStoreError> {
        self.cell
            .mutate(
                |store| store.ack_mutation(&mutation_id, new_revision.as_deref(), committed_at_ms),
                meta,
            )?
            .map_err(Into::into)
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
    ) -> Result<FfiMemoryChangeBatch, FfiParityStoreError> {
        self.cell.drain(byte_budget, |store, budget| {
            store.drain_changes(budget).into()
        })
    }

    pub fn listener_failures(&self) -> u64 {
        self.cell.listener_failures()
    }
}

/// Not called by an app today, so not exported.
impl MemoryStoreHandle {
    pub fn search_state(&self) -> Result<FfiMemorySearchState, FfiParityStoreError> {
        self.cell.read(|store| store.search_state().clone().into())
    }

    pub fn cancel_mutation(&self, mutation_id: String) -> Result<(), FfiParityStoreError> {
        self.cell
            .mutate(|store| store.cancel_mutation(&mutation_id), meta)?
            .map_err(Into::into)
    }

    pub fn fail_mutation(
        &self,
        mutation_id: String,
        reason: String,
        actual_revision: Option<String>,
    ) -> Result<(), FfiParityStoreError> {
        self.cell
            .mutate(
                |store| store.fail_mutation(&mutation_id, reason, actual_revision),
                meta,
            )?
            .map_err(Into::into)
    }

    pub fn pending_mutations(&self) -> Result<Vec<FfiPendingMemoryMutation>, FfiParityStoreError> {
        self.cell.read(|store| {
            store
                .pending_mutations()
                .into_iter()
                .map(Into::into)
                .collect()
        })
    }
}
