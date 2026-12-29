//! Version 2 of the sealed intake: an answer for one approved destination.
//!
//! [SecretIntake::open_bound] offers a key for exactly what the person approved ([Binding]). [SecretIntake::submit_bound]
//! checks the route, the sender, the envelope and that nothing changed since the approval. It writes down that the offer
//! is used, and only then decrypts. The caller's closure stores the value while this module owns the buffer and wipes it.
//!
//! Version 2 is carried over `/mesh/rpc` by `PeerRpcBody::{OpenProviderSecret, AnswerProviderSecret}`
//! (`ui_remote_panels.provider_secret_envelope/1`) and advertised via [goat2_contracts::SECRET_ENVELOPES_V2].

pub mod client;
mod ledger;
mod route;
pub mod wire;

use std::collections::HashMap;
use std::future::Future;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::MutexGuard;
use std::time::Instant;

use futures_util::FutureExt as _;

use goat2_contracts::{
    SECRET_ENVELOPES_V2, SealedSecretEnvelopeV2, SecretEnvelopeReceipt, SecretIntakeOfferV2,
    SecretRouteTrust,
};
use goat2_host_peer::peer::MESH_CAP_UI_SECRET_ENVELOPES;
use goat2_pen_proto::secret_seal::SealError;
use goat2_pen_proto::secret_seal::v2::{self, IntakeKey, Offer, VerifiedEnvelope};

pub use goat2_pen_proto::secret_seal::v2::{AllowedCallers, Binding, Durability, Sink};

use super::{DeviceSlot, Ingress, IntakeError, SecretIntake, is_full, lifetime};

/// Who sends, and how the frame came here. Both are what this host sees itself, never what the frame says.
#[derive(Debug, Clone, Copy)]
pub struct BoundSender<'a> {
    pub ingress: Ingress<'a>,
    /// For a phone behind another machine, pen_lock_enabled comes from [crate::secret_route::pen_locked].
    pub route: &'a SecretRouteTrust,
}

/// An approval as this host stored it. Both times are Unix milliseconds on this host's clock.
#[derive(Debug, Clone, Copy)]
pub struct Approval<'a> {
    pub binding: &'a Binding,
    pub approved_at: i64,
    pub expires_at: Option<i64>,
}

#[derive(Debug, Clone, Copy)]
pub struct BoundSubmission<'a> {
    pub envelope: &'a SealedSecretEnvelopeV2,
    /// What this host would offer now. A destination or config that changed since the approval refuses the answer.
    pub current: &'a Binding,
    /// Scope the value will be stored under. [SecretIntake::check_scope] refuses it after its sender was revoked, until
    /// [SecretIntake::bound_value_removed]. A value that is kept needs a scope of its own, so that it blocks no other.
    pub scope: &'a str,
}

/// The decrypted value for the time of one commit.
pub struct BoundValue<'a> {
    /// The config can still change until the value is written, so a sink compares the revision again when it writes.
    pub binding: &'a Binding,
    pub value: &'a [u8],
}

impl std::fmt::Debug for BoundValue<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("BoundValue(<redacted>)")
    }
}

/// What became of the value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Commit {
    Stored,
    /// Certainly nothing was stored.
    Refused,
    /// An error that does not prove that nothing was stored.
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnvelopeVersion {
    V1,
    V2,
}

pub(super) struct OpenOffer {
    key: IntakeKey,
    offer: Offer,
    /// Ends the offer also when the wall clock is set back.
    closes: Instant,
}

impl OpenOffer {
    fn is_expired(&self, now_ms: i64) -> bool {
        self.offer.meta.expires_at_ms <= now_ms || self.closes <= Instant::now()
    }
}

/// By offer id. Every device has its own key and nonce for the same approval.
pub(super) type OpenOffers = HashMap<String, HashMap<DeviceSlot, OpenOffer>>;

impl SecretIntake {
    /// The offer for this device. Asking again gives the same offer while it is open and nothing changed. Reads the disk.
    pub fn open_bound(
        &self,
        approval: &Approval<'_>,
        sender: &BoundSender<'_>,
        now_ms: i64,
    ) -> Result<SecretIntakeOfferV2, IntakeError> {
        let Approval {
            binding,
            approved_at,
            expires_at,
        } = *approval;
        route::check(sender)?;
        if !wire::is_valid(binding) {
            return Err(IntakeError::InvalidBinding);
        }
        let burn = self.ledger()?;
        let mut offers = self.lock_bound();
        let (slot, _) = self.bound_sender(sender)?;
        let host = self.keys.host_identity().ok_or(IntakeError::NoIdentity)?;
        if burn.is_offer_used(&binding.offer_id)? {
            return Err(IntakeError::AlreadyUsed);
        }
        // The record that was here may have had this approval as used. The person approves again.
        if burn.was_replaced_since(approved_at)? {
            return Err(IntakeError::OutcomeUnknown);
        }
        let (ttl_ms, ttl) = lifetime(expires_at, now_ms)?;

        for slots in offers.values_mut() {
            slots.retain(|_, open| !open.is_expired(now_ms));
        }
        offers.retain(|_, slots| !slots.is_empty());
        if let Some(open) = offers.get(&binding.offer_id).and_then(|s| s.get(&slot))
            && open.offer.meta.binding == *binding
            && open.offer.meta.host_id == host.node_id()
            && open.offer.meta.expires_at_ms <= now_ms.saturating_add(ttl_ms)
        {
            return Ok(wire::offer(&open.offer));
        }
        let slots = offers.entry(binding.offer_id.clone()).or_default();
        if is_full(slots, &slot) {
            return Err(IntakeError::TooManyOffers);
        }
        let (key, offer) = v2::issue_offer(&host, binding.clone(), self.boot_id, now_ms, ttl_ms)?;
        let reply = wire::offer(&offer);
        let closes = Instant::now() + ttl;
        slots.insert(slot, OpenOffer { key, offer, closes });
        Ok(reply)
    }

    /// Takes an answer once. commit stores the value and runs at most once for an approval, also after a restart. It gets
    /// the value as a loan: a copy it makes is its own to wipe. Waits for the disk and for commit.
    pub fn submit_bound(
        &self,
        submission: &BoundSubmission<'_>,
        sender: &BoundSender<'_>,
        now_ms: i64,
        commit: impl FnOnce(&BoundValue<'_>) -> Commit,
    ) -> SecretEnvelopeReceipt {
        let (key, envelope) = match self.use_up(submission, sender, now_ms) {
            Ok(used) => used,
            Err(IntakeError::OutcomeUnknown) => return SecretEnvelopeReceipt::UnknownOutcome,
            Err(error) => {
                tracing::info!(%error, "a bound secret answer was refused");
                return SecretEnvelopeReceipt::Rejected;
            }
        };
        let meta = &envelope.envelope().meta;
        let done = match v2::open(key, &envelope) {
            // The buffer is wiped when this arm ends, also when commit panics.
            Ok(value) => catch_unwind(AssertUnwindSafe(|| {
                commit(&BoundValue {
                    binding: &meta.binding,
                    value: &value,
                })
            }))
            .unwrap_or(Commit::Unknown),
            Err(_) => Commit::Refused,
        };
        let (receipt, stored) = match done {
            Commit::Stored => (SecretEnvelopeReceipt::Accepted, Some(true)),
            Commit::Refused => (SecretEnvelopeReceipt::Rejected, Some(false)),
            Commit::Unknown => (SecretEnvelopeReceipt::UnknownOutcome, None),
        };
        // When this fails, a repeat is told that the outcome is unknown, which is safe.
        let finished = self.ledger().and_then(|burn| burn.finish_use(meta, stored));
        if let Err(error) = finished {
            tracing::warn!(%error, "the end of a bound secret answer was not recorded");
        }
        receipt
    }

    /// Async counterpart to [Self::submit_bound]: burns the offer BEFORE decrypting, lends the
    /// `Zeroizing` plaintext slice to an async commit closure, wipes plaintext on return, panic,
    /// or cancellation, and records the final outcome. Cancelled or panicked commits leave
    /// `stored = NULL` so a retry observes `UnknownOutcome`.
    pub async fn submit_bound_async<F, Fut, T>(
        &self,
        submission: &BoundSubmission<'_>,
        sender: &BoundSender<'_>,
        now_ms: i64,
        commit: F,
    ) -> (SecretEnvelopeReceipt, Option<T>)
    where
        F: FnOnce(Binding, zeroize::Zeroizing<Vec<u8>>) -> Fut,
        Fut: Future<Output = (Commit, Option<T>)>,
    {
        let (key, envelope) = match self.use_up(submission, sender, now_ms) {
            Ok(used) => used,
            Err(IntakeError::OutcomeUnknown) => {
                return (SecretEnvelopeReceipt::UnknownOutcome, None);
            }
            Err(error) => {
                tracing::info!(%error, "a bound secret answer was refused");
                return (SecretEnvelopeReceipt::Rejected, None);
            }
        };
        let meta = envelope.envelope().meta.clone();
        let (done, payload) = match v2::open(key, &envelope) {
            Ok(value) => {
                let binding = meta.binding.clone();
                match AssertUnwindSafe(commit(binding, value))
                    .catch_unwind()
                    .await
                {
                    Ok((commit_res, out)) => (commit_res, out),
                    Err(_) => (Commit::Unknown, None),
                }
            }
            Err(_) => (Commit::Refused, None),
        };
        let (receipt, stored) = match done {
            Commit::Stored => (SecretEnvelopeReceipt::Accepted, Some(true)),
            Commit::Refused => (SecretEnvelopeReceipt::Rejected, Some(false)),
            Commit::Unknown => (SecretEnvelopeReceipt::UnknownOutcome, None),
        };
        let finished = self
            .ledger()
            .and_then(|burn| burn.finish_use(&meta, stored));
        if let Err(error) = finished {
            tracing::warn!(%error, "the end of a bound secret answer was not recorded");
        }
        (receipt, payload)
    }

    /// The sink deleted or replaced the value of this offer, so its sender no longer matters. Writes the disk.
    pub fn bound_value_removed(&self, offer_id: &str, now_ms: i64) -> Result<(), IntakeError> {
        self.ledger()?.discard_bound(offer_id, now_ms)
    }

    /// Every check, then the row on disk. From the row on, the offer is used whatever happens. An envelope that was used
    /// before must not be called refused when that is not certain, so a sender that proved who it is gets that answer
    /// first, also over a route that takes nothing.
    fn use_up(
        &self,
        submission: &BoundSubmission<'_>,
        sender: &BoundSender<'_>,
        now_ms: i64,
    ) -> Result<(IntakeKey, VerifiedEnvelope), IntakeError> {
        let mut offers = self.lock_bound();
        let (slot, sign_pub) = self.bound_sender(sender)?;
        let envelope = wire::envelope(submission.envelope)?;
        if envelope.device_id != slot.device {
            return Err(IntakeError::UnknownDevice);
        }
        let verified = v2::verify_envelope(envelope, &sign_pub)?;
        let meta = &verified.envelope().meta;
        let offer_id = &meta.binding.offer_id;
        let Some(open) = offers.get(offer_id).and_then(|slots| slots.get(&slot)) else {
            let known = self
                .ledger()
                .and_then(|burn| burn.why_not_open(meta, &slot, &self.boot_id));
            return Err(known.unwrap_or(IntakeError::OutcomeUnknown));
        };
        route::check(sender)?;
        if open.is_expired(now_ms) {
            return Err(IntakeError::Expired);
        }
        if open.offer.meta != *meta || meta.binding != *submission.current {
            return Err(SealError::WrongRequest.into());
        }

        let burn = self.ledger()?;
        let recorded = burn.use_offer(meta, submission.scope, &slot, now_ms);
        // The offer is now used, or its state is unknown. Either way no key for it survives, on any device.
        let key = offers
            .remove(offer_id)
            .and_then(|mut slots| slots.remove(&slot))
            .map(|open| open.key);
        match recorded {
            Ok(true) => {}
            Ok(false) => return Err(IntakeError::AlreadyUsed),
            Err(_) => {
                // The row may be on disk although the write failed. Nothing is stored, so say so if that works now.
                let _ = burn.finish_use(meta, Some(false));
                return Err(IntakeError::BurnUncertain);
            }
        }
        Ok((key.ok_or(IntakeError::Unreadable)?, verified))
    }

    /// The version for a secret that is sent to this machine. node_id is the one it proved in the handshake of the open
    /// connection, and supports reads what it advertised there. A machine that once took version 2 is never sent
    /// version 1 again, because leaving the capability out is all that an attacker would have to do. It takes answers
    /// again when it advertises version 2 again. Reads and may write the disk.
    pub fn choose_envelope_version(
        &self,
        node_id: &str,
        supports: impl Fn(&str) -> bool,
        now_ms: i64,
    ) -> Result<EnvelopeVersion, IntakeError> {
        let burn = self.ledger()?;
        if supports(SECRET_ENVELOPES_V2) {
            burn.remember_v2_peer(node_id, now_ms)?;
            return Ok(EnvelopeVersion::V2);
        }
        if burn.may_be_v2_peer(node_id, now_ms)? {
            return Err(IntakeError::PeerDowngraded);
        }
        if !supports(MESH_CAP_UI_SECRET_ENVELOPES) {
            return Err(IntakeError::PeerOutdated);
        }
        Ok(EnvelopeVersion::V1)
    }

    fn bound_sender(
        &self,
        sender: &BoundSender<'_>,
    ) -> Result<(DeviceSlot, [u8; 32]), IntakeError> {
        let (slot, sign_pub) = self.sender(&sender.ingress)?;
        // A machine that speaks for itself signs with the key its node id comes from.
        let itself = slot.node.as_ref() == Some(&slot.device);
        if itself && goat2_pen_proto::identity::node_id(&sign_pub) != slot.device {
            return Err(IntakeError::UnknownDevice);
        }
        Ok((slot, sign_pub))
    }

    /// Taken after the lock of the version 1 offers where both are needed.
    pub(super) fn lock_bound(&self) -> MutexGuard<'_, OpenOffers> {
        self.bound.lock().unwrap_or_else(|p| p.into_inner())
    }
}

#[cfg(test)]
mod tests;
