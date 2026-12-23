// Parity-Pair: packages/goat2-client/src/outbox.ts
//! Sends whose outcome is unknown, and what a person can do about them: Check, Resend or Discard
//! (React Native: apps/mobile/src/state/threadOutboxUncertain.ts).
//!
//! A send is uncertain when it left for the host and no answer came back. Every resend keeps the
//! entry's client_request_id, which the host uses to drop a repeat.

use serde::{Deserialize, Serialize};

use crate::contracts::CoreContractError;
use crate::outbox_delivery::engine::OutboxDeliveryEngine;
use crate::outbox_delivery::types::{OutboxEntry, OutboxWaitReason};
use crate::outbox_delivery::{OutboxDeliveryError, OutboxEntryKind, OutboxEntryStatus};

/// The one last_error text of an uncertain send, whatever its cause. Shipped iOS builds recognise
/// exactly this text as "Delivery uncertain" (LiveGoatCoreClient+PendingOutbox.swift). Read
/// [OutboxUncertainCause] for the cause.
pub const DELIVERY_UNCERTAIN_ERROR: &str = "socket reconnected before delivery ack";

/// Ending of the texts older app code reports for a send that lost its answer.
const UNACKED_ERROR_SUFFIX: &str = "before delivery ack";

/// Why the outcome of a send is unknown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutboxUncertainCause {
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
    /// The client reported an unknown result without saying more, or an older build stored it.
    ResultUnknown,
}

/// An entry whose last send has an unknown outcome.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OutboxUncertainDelivery {
    pub entry_id: String,
    pub client_request_id: String,
    pub environment_id: String,
    pub scope_id: String,
    pub cause: OutboxUncertainCause,
    /// A Check is running: show it as busy and disable the three actions.
    pub is_checking: bool,
    /// Nothing sends this entry again until the person picks Resend.
    pub waits_for_person: bool,
}

/// How a Check ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OutboxUncertainCheckOutcome {
    /// The host has the message. The entry left the outbox.
    Confirmed,
    /// The host does not show the message.
    StillUncertain { delivery: OutboxUncertainDelivery },
    /// The entry left the outbox, was resent or was replaced while the check ran.
    NoLongerUncertain,
}

/// True for an error text that only says the answer never came.
pub(crate) fn is_unacked_error(error: &str) -> bool {
    error.ends_with(UNACKED_ERROR_SUFFIX)
}

impl OutboxEntry {
    pub(crate) fn is_delivery_uncertain(&self) -> bool {
        self.wait_reason == Some(OutboxWaitReason::DeliveryUncertain)
    }

    /// Records that the last send has an unknown outcome.
    pub(crate) fn mark_uncertain(&mut self, cause: OutboxUncertainCause) {
        self.wait_reason = Some(OutboxWaitReason::DeliveryUncertain);
        self.last_error = Some(DELIVERY_UNCERTAIN_ERROR.to_owned());
        self.uncertain_cause = Some(cause);
        self.uncertain_checking = false;
    }

    /// Sets a wait reason a client reported.
    pub(crate) fn apply_wait_reason(&mut self, reason: Option<OutboxWaitReason>) {
        if reason == Some(OutboxWaitReason::DeliveryUncertain) {
            self.mark_uncertain(OutboxUncertainCause::ResultUnknown);
        } else {
            self.wait_reason = reason;
            self.clear_uncertain();
        }
    }

    fn clear_uncertain(&mut self) {
        if self.last_error.as_deref() == Some(DELIVERY_UNCERTAIN_ERROR) {
            self.last_error = None;
        }
        self.uncertain_cause = None;
        self.uncertain_checking = false;
    }
}

impl OutboxDeliveryEngine {
    /// Whether an uncertain message waits for the person instead of being sent again by itself.
    ///
    /// Off by default. Turn it on once the app shows Check, Resend and Discard, because without
    /// them a held message, and every later entry of its thread, would wait forever. Uncertain
    /// approvals and triage actions have no such controls and are never held themselves, but one
    /// queued behind a held message of the same thread waits with it. Not stored: set it on every
    /// start, before the first dispatch.
    pub fn set_hold_uncertain_messages(&mut self, hold: bool) {
        self.hold_uncertain_messages = hold;
    }

    fn holds_for_person(&self, entry: &OutboxEntry) -> bool {
        self.hold_uncertain_messages
            && entry.is_delivery_uncertain()
            && matches!(
                entry.kind,
                OutboxEntryKind::ThreadMessage | OutboxEntryKind::BotMessage
            )
    }

    /// True while the entry must not be dispatched: a Check is running or the person decides.
    pub(crate) fn blocks_uncertain_dispatch(&self, entry: &OutboxEntry) -> bool {
        entry.is_delivery_uncertain() && (entry.uncertain_checking || self.holds_for_person(entry))
    }

    fn uncertain_view(&self, entry: &OutboxEntry) -> Option<OutboxUncertainDelivery> {
        entry
            .is_delivery_uncertain()
            .then(|| OutboxUncertainDelivery {
                entry_id: entry.entry_id.clone(),
                client_request_id: entry.client_request_id.clone(),
                environment_id: entry.environment_id.clone(),
                scope_id: entry.scope_id.clone(),
                cause: entry
                    .uncertain_cause
                    .unwrap_or(OutboxUncertainCause::ResultUnknown),
                is_checking: entry.uncertain_checking,
                waits_for_person: self.holds_for_person(entry)
                    || entry.status == OutboxEntryStatus::FailedPermanent,
            })
    }

    /// Uncertain entries in send order.
    pub fn list_uncertain(
        &self,
        environment_id: Option<&str>,
        scope_id: Option<&str>,
    ) -> Vec<OutboxUncertainDelivery> {
        let mut found: Vec<&OutboxEntry> = self
            .entries
            .values()
            .filter(|e| environment_id.is_none_or(|id| e.environment_id == id))
            .filter(|e| scope_id.is_none_or(|id| e.scope_id == id))
            .collect();
        found.sort_by_key(|e| e.sequence_order);
        found
            .into_iter()
            .filter_map(|e| self.uncertain_view(e))
            .collect()
    }

    fn uncertain_entry(&self, entry_id: &str) -> Result<&OutboxEntry, OutboxDeliveryError> {
        let entry =
            self.entries
                .get(entry_id)
                .ok_or_else(|| OutboxDeliveryError::EntryNotFound {
                    entry_id: entry_id.to_owned(),
                })?;
        if !entry.is_delivery_uncertain() {
            return Err(OutboxDeliveryError::Contract(CoreContractError::Conflict {
                reason: format!("the delivery of outbox entry `{entry_id}` is not uncertain"),
            }));
        }
        Ok(entry)
    }

    /// Check, first half: the app is about to refresh the thread from the host. The entry is not
    /// sent again until [Self::finish_uncertain_check] or [Self::resend_uncertain].
    pub fn begin_uncertain_check(
        &mut self,
        entry_id: &str,
        now_ms: u64,
    ) -> Result<OutboxUncertainDelivery, OutboxDeliveryError> {
        if self.uncertain_entry(entry_id)?.lifetime_attempts == 0 {
            return Err(OutboxDeliveryError::Contract(CoreContractError::Conflict {
                reason: format!("outbox entry `{entry_id}` was never sent"),
            }));
        }
        self.set_checking(entry_id, true, now_ms)
    }

    /// Check, second half. host_has_message means the refreshed thread holds an input with this
    /// client_request_id; a similar text is no proof. Pass the id the check began with, so an entry
    /// replaced in the meantime is left alone.
    pub fn finish_uncertain_check(
        &mut self,
        entry_id: &str,
        client_request_id: &str,
        host_has_message: bool,
        now_ms: u64,
    ) -> Result<OutboxUncertainCheckOutcome, OutboxDeliveryError> {
        if self.acked_request_ids.contains_key(client_request_id) {
            return Ok(OutboxUncertainCheckOutcome::Confirmed);
        }
        let Some(entry) = self
            .entries
            .get(entry_id)
            .filter(|e| e.client_request_id == client_request_id)
        else {
            return Ok(OutboxUncertainCheckOutcome::NoLongerUncertain);
        };
        if host_has_message {
            // Also right when the person picked Resend meanwhile: the host already has this id.
            self.ack_delivered(client_request_id, now_ms)?;
            return Ok(OutboxUncertainCheckOutcome::Confirmed);
        }
        if !entry.is_delivery_uncertain() {
            return Ok(OutboxUncertainCheckOutcome::NoLongerUncertain);
        }
        let delivery = self.set_checking(entry_id, false, now_ms)?;
        Ok(OutboxUncertainCheckOutcome::StillUncertain { delivery })
    }

    fn set_checking(
        &mut self,
        entry_id: &str,
        checking: bool,
        now_ms: u64,
    ) -> Result<OutboxUncertainDelivery, OutboxDeliveryError> {
        if let Some(entry) = self.entries.get_mut(entry_id)
            && entry.uncertain_checking != checking
        {
            entry.uncertain_checking = checking;
            entry.updated_at_ms = now_ms;
            let snapshot = entry.clone();
            self.push_updated(snapshot);
        }
        self.entries
            .get(entry_id)
            .and_then(|entry| self.uncertain_view(entry))
            .ok_or_else(|| OutboxDeliveryError::EntryNotFound {
                entry_id: entry_id.to_owned(),
            })
    }

    /// Resend: the entry is ready to go again, with the same client_request_id and its place in the
    /// thread's order.
    pub fn resend_uncertain(
        &mut self,
        entry_id: &str,
        now_ms: u64,
    ) -> Result<OutboxEntry, OutboxDeliveryError> {
        let entry = self.uncertain_entry(entry_id)?;
        if self.is_tombstone_rejected(&entry.environment_id, entry.kind, entry.tombstone_epoch) {
            return Err(OutboxDeliveryError::TombstoneRejected {
                environment_id: entry.environment_id.clone(),
            });
        }
        self.requeue_for_person(entry_id, now_ms)
    }

    /// Discard: drops the message on this device. A copy that did reach the host stays there. An
    /// answer that arrives later is ignored, and the id is never used again.
    pub fn discard_uncertain(
        &mut self,
        entry_id: &str,
        now_ms: u64,
    ) -> Result<OutboxEntry, OutboxDeliveryError> {
        self.check_discardable(entry_id)?;
        self.cancel_entry(entry_id, now_ms)
    }

    /// Fails unless [Self::discard_uncertain] applies to the entry.
    pub fn check_discardable(&self, entry_id: &str) -> Result<(), OutboxDeliveryError> {
        self.uncertain_entry(entry_id).map(|_| ())
    }
}
