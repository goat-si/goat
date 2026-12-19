//! UniFFI handle for `goat2_client_core::domains::terminal`.

use std::sync::Arc;

use goat2_client_core::domains::terminal::TerminalStore;

use super::terminal_types::{
    FfiTerminalChangeBatch, FfiTerminalCursor, FfiTerminalDimensions, FfiTerminalMetadata,
    FfiTerminalMetadataPatch, FfiTerminalResizeCommit, FfiTerminalResizeOutcome,
    FfiTerminalSession, FfiTerminalSessionInput, FfiTerminalSnapshot,
};
use super::wake::{GuardedStore, MvpChangeListener, MvpDomainError, MvpDomainKind, WakeableStore};

impl WakeableStore for TerminalStore {
    fn revision(&self) -> u64 {
        self.revision()
    }

    fn pending_changes(&self) -> u64 {
        self.pending_changes()
    }
}

/// Panic-contained, lock-safe UniFFI handle wrapping [`TerminalStore`].
#[derive(uniffi::Object)]
pub struct TerminalStoreHandle {
    inner: GuardedStore<TerminalStore>,
}

#[uniffi::export]
impl TerminalStoreHandle {
    #[uniffi::constructor]
    pub fn new(resize_debounce_ms: u64) -> Arc<Self> {
        Arc::new(Self {
            inner: GuardedStore::new(
                MvpDomainKind::Terminal,
                TerminalStore::new(resize_debounce_ms),
            ),
        })
    }

    pub fn upsert_session(
        &self,
        input: FfiTerminalSessionInput,
    ) -> Result<FfiTerminalSession, MvpDomainError> {
        self.inner.mutate(|store| {
            store
                .upsert_session(input.into())
                .map(Into::into)
                .map_err(Into::into)
        })
    }

    pub fn set_active_session(
        &self,
        session_id: Option<String>,
    ) -> Result<Option<String>, MvpDomainError> {
        self.inner.mutate(|store| {
            store
                .set_active_session(session_id.as_deref())
                .map_err(Into::into)
        })
    }

    pub fn request_resize(
        &self,
        session_id: String,
        dimensions: FfiTerminalDimensions,
        now_ms: u64,
    ) -> Result<FfiTerminalResizeOutcome, MvpDomainError> {
        self.inner.mutate(|store| {
            store
                .request_resize(&session_id, dimensions.into(), now_ms)
                .map(Into::into)
                .map_err(Into::into)
        })
    }

    pub fn next_resize_deadline_ms(&self) -> Result<Option<u64>, MvpDomainError> {
        self.inner.read(|store| Ok(store.next_resize_deadline_ms()))
    }

    pub fn flush_due_resizes(
        &self,
        now_ms: u64,
    ) -> Result<Vec<FfiTerminalResizeCommit>, MvpDomainError> {
        self.inner.mutate(|store| {
            Ok(store
                .flush_due_resizes(now_ms)
                .into_iter()
                .map(Into::into)
                .collect())
        })
    }

    pub fn update_metadata(
        &self,
        session_id: String,
        generation: u64,
        patch: FfiTerminalMetadataPatch,
    ) -> Result<FfiTerminalMetadata, MvpDomainError> {
        self.inner.mutate(|store| {
            store
                .update_metadata(&session_id, generation, patch.into())
                .map(Into::into)
                .map_err(Into::into)
        })
    }

    pub fn begin_reconnect(
        &self,
        session_id: String,
        new_generation: u64,
    ) -> Result<u64, MvpDomainError> {
        self.inner.mutate(|store| {
            store
                .begin_reconnect(&session_id, new_generation)
                .map_err(Into::into)
        })
    }

    pub fn complete_reconnect(
        &self,
        session_id: String,
        generation: u64,
        cursor: FfiTerminalCursor,
    ) -> Result<FfiTerminalSession, MvpDomainError> {
        self.inner.mutate(|store| {
            store
                .complete_reconnect(&session_id, generation, cursor.into())
                .map(Into::into)
                .map_err(Into::into)
        })
    }

    pub fn mark_exited(
        &self,
        session_id: String,
        generation: u64,
        exit_code: Option<i32>,
    ) -> Result<(), MvpDomainError> {
        self.inner.mutate(|store| {
            store
                .mark_exited(&session_id, generation, exit_code)
                .map_err(Into::into)
        })
    }

    pub fn close_session(&self, session_id: String) -> Result<bool, MvpDomainError> {
        self.inner
            .mutate(|store| store.close_session(&session_id).map_err(Into::into))
    }

    pub fn remove_session(&self, session_id: String) -> Result<bool, MvpDomainError> {
        self.inner
            .mutate(|store| Ok(store.remove_session(&session_id)))
    }

    pub fn list_sessions(&self) -> Result<Vec<FfiTerminalSession>, MvpDomainError> {
        self.inner
            .read(|store| Ok(store.list_sessions().into_iter().map(Into::into).collect()))
    }

    pub fn session(&self, session_id: String) -> Result<FfiTerminalSession, MvpDomainError> {
        self.inner.read(|store| {
            store
                .session(&session_id)
                .map(Into::into)
                .map_err(Into::into)
        })
    }

    pub fn snapshot(&self) -> Result<FfiTerminalSnapshot, MvpDomainError> {
        self.inner.read(|store| Ok(store.snapshot().into()))
    }

    pub fn revision(&self) -> Result<u64, MvpDomainError> {
        self.inner.read(|store| Ok(store.revision()))
    }

    pub fn pending_changes(&self) -> Result<u64, MvpDomainError> {
        self.inner.read(|store| Ok(store.pending_changes()))
    }

    pub fn drain_changes(
        &self,
        byte_budget: u64,
    ) -> Result<FfiTerminalChangeBatch, MvpDomainError> {
        self.inner.drain(byte_budget, |store, budget| {
            store.drain_changes(budget).into()
        })
    }

    pub fn subscribe(&self, listener: Arc<dyn MvpChangeListener>) -> Result<u64, MvpDomainError> {
        self.inner.subscribe(listener)
    }

    pub fn unsubscribe(&self, listener_id: u64) -> bool {
        self.inner.unsubscribe(listener_id)
    }

    pub fn listener_failures(&self) -> u64 {
        self.inner.listener_failures()
    }
}
