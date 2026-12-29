//! UniFFI object handles (`FeedReducerHandle` and `RowProjectorHandle`).

use crate::engine::ClientCoreEngine;
use crate::error::ClientCoreError;
use crate::indexes::CardIndexes;
use goat2_client_core::projection::{
    FeedApplyOutcome, FeedEntry, FeedReducer, RowBatch, RowBatchInput, RowProjector,
};
use goat2_client_core::{ChangeBatch, IndexNotifications, StreamScope};
use std::sync::{Arc, Mutex};

use super::FFI_DRAIN_LIMITS;
use super::bounds::{
    check_batch_input_bounds, check_change_batch_bounds, check_entries_bounds,
    check_index_notifications_bounds,
};
use super::json_decode::json_decode_batch_input;
use super::types::{
    FfiDrainOutcome, FfiFeedApplyOutcome, FfiFeedEntry, FfiFeedRow, FfiProjectorOptions,
    FfiProjectorStats, FfiRowBatch, FfiRowBatchInput, RowProjectorError,
};

/// Thread-safe Rust SSOT feed reducer (Level 2 in the FFI lock hierarchy).
#[derive(uniffi::Object)]
pub struct FeedReducerHandle {
    pub(crate) inner: Mutex<FeedReducer>,
}

impl std::fmt::Debug for FeedReducerHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FeedReducerHandle").finish_non_exhaustive()
    }
}

impl FeedReducerHandle {
    fn lock_reducer(&self) -> Result<std::sync::MutexGuard<'_, FeedReducer>, ClientCoreError> {
        self.inner.lock().map_err(|_| ClientCoreError::Poisoned)
    }
}

#[uniffi::export]
impl FeedReducerHandle {
    #[uniffi::constructor]
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(FeedReducer::new()),
        })
    }

    pub fn revision(&self) -> Result<u64, ClientCoreError> {
        Ok(self.lock_reducer()?.revision())
    }

    pub fn row_count(&self) -> Result<u32, ClientCoreError> {
        Ok(self.lock_reducer()?.row_count() as u32)
    }

    pub fn rows(&self) -> Result<Vec<FfiFeedRow>, ClientCoreError> {
        Ok(self
            .lock_reducer()?
            .rows()
            .into_iter()
            .map(Into::into)
            .collect())
    }

    pub fn row_by_id(&self, id: String) -> Result<Option<FfiFeedRow>, ClientCoreError> {
        Ok(self.lock_reducer()?.row_by_id(&id).cloned().map(Into::into))
    }

    pub fn row_at(&self, index: u32) -> Result<Option<FfiFeedRow>, ClientCoreError> {
        Ok(self
            .lock_reducer()?
            .row_at(index as usize)
            .cloned()
            .map(Into::into))
    }

    pub fn position_of(&self, id: String) -> Result<Option<u32>, ClientCoreError> {
        Ok(self.lock_reducer()?.position_of(&id).map(|p| p as u32))
    }

    /// Applies a typed `FfiRowBatch` atomically. Validates hard FFI bounds before locking.
    pub fn apply_batch(&self, batch: FfiRowBatch) -> Result<FfiFeedApplyOutcome, ClientCoreError> {
        let input = RowBatchInput::from(RowBatch::from(batch));
        check_batch_input_bounds(&input)?;
        let mut reducer = self.lock_reducer()?;
        Ok(reducer.apply_batch_input(input).into())
    }

    /// Applies a structured ingress batch preserving per-op `Invalid` sentinels for exact
    /// first-error ordering parity. Validates hard FFI bounds before locking.
    pub fn apply_batch_input(
        &self,
        batch: FfiRowBatchInput,
    ) -> Result<FfiFeedApplyOutcome, ClientCoreError> {
        let input = RowBatchInput::from(batch);
        check_batch_input_bounds(&input)?;
        let mut reducer = self.lock_reducer()?;
        Ok(reducer.apply_batch_input(input).into())
    }

    /// Legacy JSON compatibility path (OTA pre-refactor JS bundles). Checks raw byte length and
    /// decodes *before* acquiring the mutex.
    pub fn apply_batch_json(
        &self,
        raw_json: String,
    ) -> Result<FfiFeedApplyOutcome, ClientCoreError> {
        let input = json_decode_batch_input(&raw_json)?;
        let mut reducer = self.lock_reducer()?;
        Ok(reducer.apply_batch_input(input).into())
    }

    pub fn reset(&self) -> Result<(), ClientCoreError> {
        self.lock_reducer()?.reset();
        Ok(())
    }
}

/// Thread-safe Rust `RowProjector` handle (Level 1 in the FFI lock hierarchy).
#[derive(uniffi::Object)]
pub struct RowProjectorHandle {
    pub(super) inner: Mutex<RowProjector>,
}

impl std::fmt::Debug for RowProjectorHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RowProjectorHandle").finish_non_exhaustive()
    }
}

impl RowProjectorHandle {
    fn lock_projector(&self) -> Result<std::sync::MutexGuard<'_, RowProjector>, RowProjectorError> {
        self.inner.lock().map_err(|_| RowProjectorError::Poisoned)
    }
}

#[uniffi::export]
impl RowProjectorHandle {
    #[uniffi::constructor]
    pub fn new(scope: StreamScope, options: FfiProjectorOptions) -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(RowProjector::with_options(scope, options.into())),
        })
    }

    /// Creates a projector taking over an existing native feed view at `native_revision` with
    /// monotonic floor `issued_floor` so late batches from an older projector are refused as gaps.
    #[uniffi::constructor]
    pub fn for_view(
        scope: StreamScope,
        options: FfiProjectorOptions,
        native_revision: u64,
        issued_floor: u64,
    ) -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(RowProjector::for_view(
                scope,
                options.into(),
                native_revision,
                issued_floor,
            )),
        })
    }

    pub fn is_inert(&self) -> Result<bool, RowProjectorError> {
        Ok(self.lock_projector()?.is_inert())
    }

    pub fn stats(&self) -> Result<FfiProjectorStats, RowProjectorError> {
        Ok(self.lock_projector()?.stats().into())
    }

    /// Sets structural entries against `indexes` (validates bounds before locking; lock order: Level 1 -> Level 3).
    pub fn set_entries(
        &self,
        entries: Vec<FfiFeedEntry>,
        indexes: Arc<CardIndexes>,
    ) -> Result<(), RowProjectorError> {
        let core_entries: Vec<FeedEntry> = entries.into_iter().map(Into::into).collect();
        check_entries_bounds(&core_entries)?;
        let mut projector = self.lock_projector()?;
        let res = indexes.with_core(|idx| projector.set_entries(core_entries, idx))?;
        res.map_err(Into::into)
    }

    /// Bounded, lossless drain: returns `BatchTooLarge` without mutating the queue or
    /// `issued_revision` if `byte_budget` or the planned batch exceeds hard FFI limits.
    pub fn drain(&self, byte_budget: u64) -> Result<Option<FfiRowBatch>, RowProjectorError> {
        let mut projector = self.lock_projector()?;
        let drained = projector
            .try_drain_bounded(byte_budget, &FFI_DRAIN_LIMITS)
            .map_err(|e| RowProjectorError::BatchTooLarge { reason: e.reason })?;
        Ok(drained.map(Into::into))
    }

    pub fn reset_window(&self, native_revision: u64) -> Result<(), RowProjectorError> {
        self.lock_projector()?.reset_window(native_revision);
        Ok(())
    }

    /// Atomically drains one bounded batch from the projector and commits it into `store`
    /// (lock order: Level 1 -> Level 2). On refusal, immediately resets the projector window to
    /// the store's reported revision inside the same transaction.
    pub fn drain_into_store(
        &self,
        store: Arc<FeedReducerHandle>,
        byte_budget: u64,
    ) -> Result<FfiDrainOutcome, RowProjectorError> {
        let mut projector = self.lock_projector()?;
        let mut reducer = store.lock_reducer()?;
        let Some(batch) = projector
            .try_drain_bounded(byte_budget, &FFI_DRAIN_LIMITS)
            .map_err(|e| RowProjectorError::BatchTooLarge { reason: e.reason })?
        else {
            return Ok(FfiDrainOutcome::Empty);
        };
        match reducer.apply_batch(batch) {
            FeedApplyOutcome::Applied { batch } => Ok(FfiDrainOutcome::Applied {
                batch: batch.into(),
            }),
            FeedApplyOutcome::Rejected {
                reason,
                op_index,
                revision,
            } => {
                projector.reset_window(revision);
                Ok(FfiDrainOutcome::RejectedAndReset {
                    reason: reason.into(),
                    op_index,
                    revision,
                })
            }
        }
    }
}

/// Not called by an app today, so not exported.
impl RowProjectorHandle {
    pub fn issued_revision(&self) -> Result<u64, RowProjectorError> {
        Ok(self.lock_projector()?.issued_revision())
    }

    /// Seeds live streams from `engine` (lock order: Level 1 -> Level 4).
    pub fn seed_streams(&self, engine: Arc<ClientCoreEngine>) -> Result<(), RowProjectorError> {
        let mut projector = self.lock_projector()?;
        let res = engine.with_core_ref(|core| projector.seed_streams(core))?;
        res.map_err(Into::into)
    }

    pub fn apply_change_batch(&self, batch: ChangeBatch) -> Result<(), RowProjectorError> {
        check_change_batch_bounds(&batch)?;
        let mut projector = self.lock_projector()?;
        projector.apply_change_batch(&batch).map_err(Into::into)
    }

    /// Applies card/follower index notifications (validates bounds before locking; lock order: Level 1 -> Level 3).
    pub fn apply_index_notifications(
        &self,
        indexes: Arc<CardIndexes>,
        notifications: IndexNotifications,
    ) -> Result<(), RowProjectorError> {
        check_index_notifications_bounds(&notifications)?;
        let mut projector = self.lock_projector()?;
        indexes.with_core(|idx| projector.apply_index_notifications(idx, &notifications))?;
        Ok(())
    }

    /// Refreshes all card/follower sections from `indexes` (lock order: Level 1 -> Level 3).
    pub fn refresh_cards(&self, indexes: Arc<CardIndexes>) -> Result<(), RowProjectorError> {
        let mut projector = self.lock_projector()?;
        indexes.with_core(|idx| projector.refresh_cards(idx))?;
        Ok(())
    }
}
