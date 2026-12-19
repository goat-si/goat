//! Thin UniFFI handle for `goat2_client_core::domains::live_view::LiveViewStore`.

use std::sync::Arc;

use goat2_client_core::domains::live_view::LiveViewStore;

pub use super::live_view_input::{
    FfiLiveViewInputAction, FfiLiveViewPointerButton, FfiValidatedLiveViewInput,
};
pub use super::live_view_types::{
    FfiControlLease, FfiControlLeaseHolder, FfiLiveViewAccessMode, FfiLiveViewChange,
    FfiLiveViewChangeBatch, FfiLiveViewFrameTelemetryInput, FfiLiveViewSession,
    FfiLiveViewSessionStatus, FfiLiveViewTargetKind, FfiLiveViewTelemetry, FfiPrivacyCurtainReason,
    FfiPrivacyCurtainState,
};
use super::wake::{FfiParityDomain, FfiParityStoreError, ParityChangeListener, ParityStoreCell};
use crate::rpc_ffi::FfiRpcRequestSpec;

/// Thread-safe UniFFI facade over [`LiveViewStore`] with lock-safe wake signaling.
#[derive(uniffi::Object)]
pub struct LiveViewStoreHandle {
    cell: ParityStoreCell<LiveViewStore>,
}

fn meta(store: &LiveViewStore) -> (u64, u64) {
    (store.revision(), store.pending_changes())
}

#[uniffi::export]
impl LiveViewStoreHandle {
    #[uniffi::constructor]
    pub fn new(environment_id: String) -> Arc<Self> {
        Arc::new(Self {
            cell: ParityStoreCell::new(
                FfiParityDomain::LiveView,
                LiveViewStore::new(environment_id),
            ),
        })
    }

    pub fn open_session(
        &self,
        session_id: String,
        target_kind: FfiLiveViewTargetKind,
        target_id: String,
        access_mode: FfiLiveViewAccessMode,
    ) -> Result<FfiLiveViewSession, FfiParityStoreError> {
        self.cell
            .mutate(
                |store| {
                    store.open_session(
                        session_id,
                        target_kind.into(),
                        target_id,
                        access_mode.into(),
                    )
                },
                meta,
            )?
            .map(Into::into)
            .map_err(Into::into)
    }

    pub fn session(
        &self,
        session_id: String,
    ) -> Result<Option<FfiLiveViewSession>, FfiParityStoreError> {
        self.cell
            .read(|store| store.session(&session_id).cloned().map(Into::into))
    }

    pub fn sessions(&self) -> Result<Vec<FfiLiveViewSession>, FfiParityStoreError> {
        self.cell
            .read(|store| store.sessions().into_iter().map(Into::into).collect())
    }

    pub fn set_session_status(
        &self,
        session_id: String,
        status: FfiLiveViewSessionStatus,
    ) -> Result<(), FfiParityStoreError> {
        self.cell
            .mutate(
                |store| store.set_session_status(&session_id, status.into()),
                meta,
            )?
            .map_err(Into::into)
    }

    pub fn set_access_mode(
        &self,
        session_id: String,
        mode: FfiLiveViewAccessMode,
    ) -> Result<(), FfiParityStoreError> {
        self.cell
            .mutate(
                |store| store.set_access_mode(&session_id, mode.into()),
                meta,
            )?
            .map_err(Into::into)
    }

    pub fn set_privacy_curtain(
        &self,
        session_id: String,
        state: FfiPrivacyCurtainState,
    ) -> Result<(), FfiParityStoreError> {
        self.cell
            .mutate(
                |store| store.set_privacy_curtain(&session_id, state.into()),
                meta,
            )?
            .map_err(Into::into)
    }

    pub fn ingest_frame_telemetry(
        &self,
        session_id: String,
        frame: FfiLiveViewFrameTelemetryInput,
    ) -> Result<FfiLiveViewTelemetry, FfiParityStoreError> {
        self.cell
            .mutate(
                |store| store.ingest_frame_telemetry(&session_id, frame.into()),
                meta,
            )?
            .map(Into::into)
            .map_err(Into::into)
    }

    pub fn build_acquire_control_request(
        &self,
        session_id: String,
    ) -> Result<FfiRpcRequestSpec, FfiParityStoreError> {
        self.cell
            .read(|store| store.build_acquire_control_request(&session_id))?
            .map(Into::into)
            .map_err(Into::into)
    }

    pub fn apply_control_lease(
        &self,
        session_id: String,
        lease: FfiControlLease,
    ) -> Result<(), FfiParityStoreError> {
        self.cell
            .mutate(
                |store| store.apply_control_lease(&session_id, lease.into()),
                meta,
            )?
            .map_err(Into::into)
    }

    pub fn build_release_control_request(
        &self,
        session_id: String,
    ) -> Result<FfiRpcRequestSpec, FfiParityStoreError> {
        self.cell
            .mutate(
                |store| store.build_release_control_request(&session_id),
                meta,
            )?
            .map(Into::into)
            .map_err(Into::into)
    }

    pub fn prepare_input_action(
        &self,
        session_id: String,
        action: FfiLiveViewInputAction,
        now_ms: u64,
    ) -> Result<FfiValidatedLiveViewInput, FfiParityStoreError> {
        self.cell
            .mutate(
                |store| store.prepare_input_action(&session_id, action.into(), now_ms),
                meta,
            )?
            .map(Into::into)
            .map_err(Into::into)
    }

    pub fn close_session(&self, session_id: String) -> Result<bool, FfiParityStoreError> {
        self.cell
            .mutate(|store| store.close_session(&session_id), meta)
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
    ) -> Result<FfiLiveViewChangeBatch, FfiParityStoreError> {
        self.cell.drain(byte_budget, |store, budget| {
            store.drain_changes(budget).into()
        })
    }

    pub fn listener_failures(&self) -> u64 {
        self.cell.listener_failures()
    }
}
