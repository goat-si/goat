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
#[cfg(test)]
mod tests_uncertain;

use goat2_client_core::outbox_delivery::{
    OutboxUncertainCause, OutboxUncertainCheckOutcome, OutboxUncertainDelivery,
};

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

/// Why the outcome of a send is unknown. Word it in the app; the entry's last_error is the same
/// fixed text for all of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiOutboxUncertainCause {
    /// The connection dropped before the host answered.
    ConnectionLost,
    /// The app reconnected while the send was still waiting for its answer.
    ConnectionReplaced,
    /// The host did not answer in time.
    TimedOut,
    /// The app cancelled its own wait for the answer.
    Cancelled,
    /// The app stopped while the send was on its way.
    AppRestarted,
    /// The app reported an unknown result, or an older build stored it.
    ResultUnknown,
}

impl From<OutboxUncertainCause> for FfiOutboxUncertainCause {
    fn from(v: OutboxUncertainCause) -> Self {
        match v {
            OutboxUncertainCause::ConnectionLost => Self::ConnectionLost,
            OutboxUncertainCause::ConnectionReplaced => Self::ConnectionReplaced,
            OutboxUncertainCause::TimedOut => Self::TimedOut,
            OutboxUncertainCause::Cancelled => Self::Cancelled,
            OutboxUncertainCause::AppRestarted => Self::AppRestarted,
            OutboxUncertainCause::ResultUnknown => Self::ResultUnknown,
        }
    }
}

/// An outbox entry whose last send has an unknown outcome.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiOutboxUncertainDelivery {
    pub entry_id: String,
    pub client_request_id: String,
    pub environment_id: String,
    pub scope_id: String,
    pub cause: FfiOutboxUncertainCause,
    /// A Check is running: show it as busy and disable the three actions.
    pub is_checking: bool,
    /// Nothing sends this entry again until the person picks Resend. When false, it goes again by
    /// itself on the next dispatch.
    pub waits_for_person: bool,
}

impl From<OutboxUncertainDelivery> for FfiOutboxUncertainDelivery {
    fn from(v: OutboxUncertainDelivery) -> Self {
        Self {
            entry_id: v.entry_id,
            client_request_id: v.client_request_id,
            environment_id: v.environment_id,
            scope_id: v.scope_id,
            cause: v.cause.into(),
            is_checking: v.is_checking,
            waits_for_person: v.waits_for_person,
        }
    }
}

/// How a Check ended.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum FfiOutboxUncertainCheckOutcome {
    /// The host has the message. The entry left the outbox.
    Confirmed,
    /// The host does not show the message.
    StillUncertain {
        delivery: FfiOutboxUncertainDelivery,
    },
    /// The entry left the outbox, was resent or was replaced while the check ran.
    NoLongerUncertain,
}

impl From<OutboxUncertainCheckOutcome> for FfiOutboxUncertainCheckOutcome {
    fn from(v: OutboxUncertainCheckOutcome) -> Self {
        match v {
            OutboxUncertainCheckOutcome::Confirmed => Self::Confirmed,
            OutboxUncertainCheckOutcome::StillUncertain { delivery } => Self::StillUncertain {
                delivery: delivery.into(),
            },
            OutboxUncertainCheckOutcome::NoLongerUncertain => Self::NoLongerUncertain,
        }
    }
}

/// Check, Resend and Discard for a send whose outcome is unknown.
#[uniffi::export]
impl ComposerOutboxHandle {
    /// Whether an uncertain message waits for the person instead of being sent again by itself.
    ///
    /// Off by default. Turn it on only in an app that shows Check, Resend and Discard, on every
    /// start and before the first dispatch: a held message also holds every later entry of its
    /// thread, approvals included. An uncertain approval or triage action is never held itself.
    pub fn set_hold_uncertain_outbox_messages(&self, hold: bool) -> Result<(), FfiOutboxError> {
        self.lock_state_outbox()?
            .outbox
            .set_hold_uncertain_messages(hold);
        Ok(())
    }

    /// Resend. The entry keeps its client_request_id, so the host drops a repeat.
    pub fn resend_uncertain_outbox_entry(
        &self,
        entry_id: String,
        now_ms: u64,
    ) -> Result<FfiOutboxEntry, FfiOutboxError> {
        self.mutate_outbox(|outbox| {
            outbox
                .resend_uncertain(&entry_id, now_ms)
                .map(Into::into)
                .map_err(Into::into)
        })
    }
}

/// Not called by an app today, so not exported.
impl ComposerOutboxHandle {
    /// Entries with an unknown outcome, in send order. Read it again when drain_outbox_changes
    /// reports an entry with wait_reason DeliveryUncertain.
    pub fn list_uncertain_outbox_deliveries(
        &self,
        environment_id: Option<String>,
        scope_id: Option<String>,
    ) -> Result<Vec<FfiOutboxUncertainDelivery>, FfiOutboxError> {
        Ok(self
            .lock_state_outbox()?
            .outbox
            .list_uncertain(environment_id.as_deref(), scope_id.as_deref())
            .into_iter()
            .map(Into::into)
            .collect())
    }

    /// Check, first half. Call it, refresh the thread from the host, then call
    /// finish_uncertain_outbox_check, also when the refresh failed.
    pub fn begin_uncertain_outbox_check(
        &self,
        entry_id: String,
        now_ms: u64,
    ) -> Result<FfiOutboxUncertainDelivery, FfiOutboxError> {
        self.mutate_outbox(|outbox| {
            outbox
                .begin_uncertain_check(&entry_id, now_ms)
                .map(Into::into)
                .map_err(Into::into)
        })
    }

    /// Check, second half. Set host_has_message only when the refreshed thread holds an input with
    /// this client_request_id. A similar text is no proof, and a wrong yes loses the message.
    pub fn finish_uncertain_outbox_check(
        &self,
        entry_id: String,
        client_request_id: String,
        host_has_message: bool,
        now_ms: u64,
    ) -> Result<FfiOutboxUncertainCheckOutcome, FfiOutboxError> {
        self.mutate_outbox(|outbox| {
            outbox
                .finish_uncertain_check(&entry_id, &client_request_id, host_has_message, now_ms)
                .map(Into::into)
                .map_err(Into::into)
        })
    }

    /// Discard. Drops the message on this device. A copy that did reach the host stays there.
    pub fn discard_uncertain_outbox_entry(
        &self,
        entry_id: String,
        now_ms: u64,
    ) -> Result<FfiOutboxEntry, FfiOutboxError> {
        self.lock_state_outbox()?
            .outbox
            .check_discardable(&entry_id)?;
        self.cancel_outbox_entry(entry_id, now_ms)
    }
}
