//! Thread message outbox, bot outbox, triage outbox, and offline approval sync engine (`M1-E`).
//!
//! Disjoint lane ownership: `M1-E` owns `crates/goat2-client-core/src/outbox_delivery/**` and
//! `crates/goat2-client-ffi/src/composer_outbox_ffi.rs`.

mod backoff;
mod dispatch;
mod dispatch_uploads;
mod engine;
mod mutations;
mod snapshot;
mod types;
mod uncertain;

#[cfg(test)]
mod regression_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_swap;
#[cfg(test)]
mod tests_uncertain;

use crate::contracts::CoreContractError;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Maximum active entries retained concurrently in [`OutboxDeliveryEngine`].
pub const MAX_OUTBOX_ENTRIES: usize = 1_024;

/// Maximum acknowledged `client_request_id` entries retained in the idempotency dedup ledger.
pub const MAX_ACKED_REQUEST_LEDGER: usize = 4_096;

/// Default lease timeout for `InFlight` outbox entries (40 seconds) before automatic reaping
/// inside [`OutboxDeliveryEngine::take_ready_for_dispatch`].
pub const DEFAULT_IN_FLIGHT_TIMEOUT_MS: u64 = 40_000;

/// Canonical user-facing fallback error for exhausted attachment upload retries (matches RN / iOS).
pub const UPLOAD_RETRY_EXHAUSTED_MESSAGE: &str =
    "Attachment upload failed. Retry to send this message.";

/// Category of queued outbound work managed by the outbox delivery engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutboxEntryKind {
    ThreadMessage,
    BotMessage,
    TriageAction,
    OfflineApproval,
}

/// Lifecycle state of an outbox entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutboxEntryStatus {
    Queued,
    InFlight,
    RetryScheduled,
    FailedPermanent,
    Delivered,
}

/// Typed error surface for `M1-E` outbox delivery operations.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum OutboxDeliveryError {
    #[error("outbox entry `{entry_id}` was not found")]
    EntryNotFound { entry_id: String },
    #[error("outbox dispatch blocked until cutover migration cleanup completes")]
    MigrationCleanupPending,
    #[error("offline approval tombstone floor rejected replay for `{environment_id}`")]
    TombstoneRejected { environment_id: String },
    #[error(transparent)]
    Contract(#[from] CoreContractError),
}

pub use backoff::{DEFAULT_BASE_DELAY_MS, DEFAULT_MAX_ATTEMPTS, DEFAULT_MAX_DELAY_MS, RetryPolicy};
pub use engine::OutboxDeliveryEngine;
pub use snapshot::{
    OUTBOX_SNAPSHOT_SCHEMA_VERSION, OutboxAckedLedgerEntry, OutboxPersistentSnapshot,
    OutboxRestoreReport,
};
pub use types::{
    OutboxChange, OutboxChangeBatch, OutboxEnqueueOutcome, OutboxEnqueueRequest, OutboxEntry,
    OutboxUploadedAttachment, OutboxWaitReason,
};
pub use uncertain::{
    DELIVERY_UNCERTAIN_ERROR, OutboxUncertainCause, OutboxUncertainCheckOutcome,
    OutboxUncertainDelivery,
};
