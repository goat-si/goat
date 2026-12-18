//! Thread message outbox, bot outbox, triage outbox, and offline approval sync engine (`M1-E`).
//!
//! Disjoint lane ownership: `M1-E` owns `crates/goat2-client-core/src/outbox_delivery/**` and
//! `crates/goat2-client-ffi/src/composer_outbox_ffi.rs`.

use crate::contracts::CoreContractError;
use serde::{Deserialize, Serialize};
use thiserror::Error;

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
