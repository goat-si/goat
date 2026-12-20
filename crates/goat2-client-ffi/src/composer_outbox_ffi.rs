//! UniFFI megazord seam for `M1-E` (`ComposerOutboxHandle`, drafts, attachment path rebasing,
//! `@mention`/`/slash` triggers, and idempotent outbox delivery / offline approval sync).
//!
//! Disjoint lane ownership: `M1-E` owns `crates/goat2-client-ffi/src/composer_outbox_ffi.rs` and
//! `crates/goat2-client-ffi/src/composer_outbox_ffi/**`.
//! Registered via `pub mod` in `lib.rs` (UniFFI exports items directly without root glob re-exports).

mod edit_session;
mod handle;
mod outbox_types;
mod persistence;
mod state;
mod types;

#[cfg(test)]
mod edit_tests;
#[cfg(test)]
mod tests;

pub use goat2_client_core::composer::ComposerError;
pub use goat2_client_core::outbox_delivery::OutboxDeliveryError;

pub use handle::ComposerOutboxHandle;
pub use outbox_types::{
    FfiComposerOutboxHandleStats, FfiComposerOutboxWakeSignal, FfiOutboxChange,
    FfiOutboxChangeBatch, FfiOutboxEnqueueOutcome, FfiOutboxEnqueueRequest, FfiOutboxEntry,
    FfiOutboxEntryKind, FfiOutboxEntryStatus, FfiOutboxError, FfiOutboxRetryPolicy,
    FfiOutboxUploadedAttachment, FfiOutboxWaitReason, FfiSubmitDraftOutcome,
};
pub use state::{
    composer_extract_trigger, composer_rebase_ios_attachment_path, composer_replace_trigger_token,
};
pub use types::{
    ComposerOutboxWakeListener, FfiComposerAttachment, FfiComposerChange, FfiComposerChangeBatch,
    FfiComposerDraftKey, FfiComposerDraftState, FfiComposerError, FfiComposerInteractionMode,
    FfiComposerModelSelection, FfiComposerTriggerKind, FfiComposerTriggerMatch, FfiMentionPrefix,
    FfiReasoningEffort, FfiTokenReplacement, FfiValidatedSendPayload,
};
