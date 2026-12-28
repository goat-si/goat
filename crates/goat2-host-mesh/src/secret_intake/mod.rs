//! One-time intake of sealed secret answers on the machine that asked for them.
//!
//! [SecretIntake::open] makes a key for one request and one device. [SecretIntake::receive] checks the sender and the
//! envelope, records the request as used on disk, and only then decrypts. The keys live in memory, so a restart ends
//! every open offer.
//!
//! [bound] is version 2: the same intake for an answer that may go to one approved destination only.

pub mod bound;
mod burn;
pub mod command;
mod gate;
mod keys;
pub mod mcp_env_sink;
pub mod plain;
mod retry;
pub(crate) mod wire;

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use goat2_contracts::{
    RequestId, SealedSecretEnvelope, SecretDelivery, SecretIntakeOffer, SecretRequestKind, ThreadId,
};
use goat2_pen_proto::identity::PenIdentity;
use goat2_pen_proto::secret_seal::{
    self, IntakeKey, MAX_TTL_MS, Meta, Offer, OfferRequest, SealError,
};
use zeroize::Zeroizing;

pub use burn::{BurnId, BurnLedger, BurnSource, BurnedRequest, RevokedSource};
pub use gate::RemoveAnswer;
pub use keys::{HostKeys, IntakeKeys};
pub use retry::retry_removals;

/// Devices that may hold an open offer for one request at the same time.
const MAX_OFFERS_PER_REQUEST: usize = 16;
/// Of these, for phones that one linked machine vouches for. It names them itself, so it must not be able to fill
/// the places of this machine's own phones.
const MAX_OFFERS_PER_NODE: usize = 4;

/// Why a sealed answer was refused. The text is fixed and never quotes input.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum IntakeError {
    #[error("this secret request was already answered")]
    AlreadyUsed,
    #[error("the record of used secret requests is not available")]
    LedgerUnavailable,
    /// Nothing was decrypted, and the request may count as used.
    #[error("the answer could not be recorded, so this secret request is closed")]
    BurnUncertain,
    /// The request is used, and its answer could not be opened.
    #[error("the answer could not be opened, so this secret request is closed")]
    Unreadable,
    /// The scope may hold a value from a phone or machine that was revoked.
    #[error("secrets here wait until this machine has checked who sent them")]
    SourceUnknown,
    #[error("this machine has no Pen identity")]
    NoIdentity,
    #[error("this device has no registered signing key")]
    UnknownDevice,
    #[error("a sealed answer may pass through one machine only")]
    Forwarded,
    #[error("no offer is open for this secret request")]
    NotOpen,
    #[error("the offer for this secret request expired")]
    Expired,
    #[error("too many devices are answering this secret request")]
    TooManyOffers,
    #[error("this secret may only travel directly or with Pen Lock on")]
    RouteRefused,
    #[error("the destination of this secret is not valid")]
    InvalidBinding,
    /// The value may have been stored. Never retry by itself.
    #[error("it is not known whether this secret was stored")]
    OutcomeUnknown,
    #[error(
        "the other machine no longer takes answers bound to a destination, so nothing was sent"
    )]
    PeerDowngraded,
    #[error("the other machine cannot take sealed answers yet")]
    PeerOutdated,
    #[error(transparent)]
    Envelope(#[from] SealError),
}

impl IntakeError {
    /// Whether the refused call itself used the request up. It is false for [Self::AlreadyUsed]: another call did that,
    /// and its answer may be on its way.
    pub fn used_up(self) -> bool {
        matches!(self, Self::BurnUncertain | Self::Unreadable)
    }
}

/// Who sent a frame, as the authenticated connection states it and never as the frame itself does.
#[derive(Debug, Clone, Copy)]
pub enum Ingress<'a> {
    PairedDevice {
        id: &'a str,
        noise_pub: &'a str,
    },
    /// A linked machine passed on the frame of a phone in its own list. This machine does not know that phone, so the
    /// linked machine vouches for its key.
    Peer {
        node_id: &'a str,
        /// Machines between the person's own host and this one.
        proxied_hop: u8,
        device_id: &'a str,
        device_sign_pub: &'a str,
    },
}

/// The pending request as this machine stored it.
#[derive(Debug, Clone, Copy)]
pub struct IntakeRequest<'a> {
    pub thread_id: &'a ThreadId,
    pub request_id: &'a RequestId,
    pub kind: &'a SecretRequestKind,
    pub delivery: Option<&'a SecretDelivery>,
    pub canonical_origin: Option<&'a str>,
    /// Unix milliseconds.
    pub expires_at: Option<i64>,
}

/// A sealed answer with the request its frame names.
#[derive(Debug, Clone, Copy)]
pub struct Submission<'a> {
    pub thread_id: &'a ThreadId,
    pub request_id: &'a RequestId,
    /// Scope the value will be stored under.
    pub scope: &'a str,
    pub envelope: &'a SealedSecretEnvelope,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct DeviceSlot {
    device: String,
    node: Option<String>,
}

struct OpenOffer {
    key: IntakeKey,
    offer: Offer,
    /// Ends the offer also when the wall clock is set back.
    closes: Instant,
}

type OpenOffers = HashMap<(String, String), HashMap<DeviceSlot, OpenOffer>>;

pub struct SecretIntake {
    keys: Box<dyn IntakeKeys>,
    /// None when it did not open: then no sealed answer is taken.
    burn: Option<BurnLedger>,
    /// When the last answer may have been stored, for a ledger that did not open.
    unopened_since: Option<i64>,
    compared: gate::Compared,
    remove_answer: OnceLock<RemoveAnswer>,
    /// Wakes [retry_removals]: something is left to remove, or this intake is gone.
    removals: Arc<tokio::sync::Notify>,
    /// Held through a whole open, receive or revoke, so that a revoke never falls between a check and its use.
    offers: Mutex<OpenOffers>,
    /// The open offers of [bound], with the same rule.
    bound: Mutex<bound::OpenOffers>,
    /// Random for each start, so an envelope names the run of this host it was made for.
    boot_id: [u8; 16],
}

impl SecretIntake {
    /// Opens the ledger in the data folder. Without one the intake refuses every answer, and still guards the values
    /// that came in before.
    pub fn open_in(data_dir: &Path, keys: Box<dyn IntakeKeys>) -> Self {
        let unopened_since = BurnLedger::last_marked_answer(data_dir);
        Self {
            keys,
            burn: BurnLedger::open(data_dir).ok(),
            unopened_since,
            compared: gate::Compared::default(),
            remove_answer: OnceLock::new(),
            removals: Arc::default(),
            offers: Mutex::default(),
            bound: Mutex::default(),
            boot_id: uuid::Uuid::new_v4().into_bytes(),
        }
    }

    /// This machine's Pen identity, read for this use.
    pub fn identity(&self) -> Option<PenIdentity> {
        self.keys.host_identity()
    }

    pub fn ledger(&self) -> Result<&BurnLedger, IntakeError> {
        self.burn.as_ref().ok_or(IntakeError::LedgerUnavailable)
    }

    /// The offer for this device. Asking again gives the same offer while it is open. Reads the disk.
    pub fn open(
        &self,
        request: &IntakeRequest<'_>,
        ingress: &Ingress<'_>,
        now_ms: i64,
    ) -> Result<SecretIntakeOffer, IntakeError> {
        let mut offers = self.lock();
        let (slot, _) = self.sender(ingress)?;
        let host = self.keys.host_identity().ok_or(IntakeError::NoIdentity)?;
        let host_id = host.node_id();
        let thread_id = request.thread_id.as_str();
        let request_id = request.request_id.as_str();
        let burn = self.ledger()?;
        if burn.is_burned(request_id, thread_id, &host_id)? {
            return Err(IntakeError::AlreadyUsed);
        }
        let (ttl_ms, ttl) = lifetime(request.expires_at, now_ms)?;

        drop_expired(&mut offers, now_ms);
        let slots = offers
            .entry((thread_id.to_owned(), request_id.to_owned()))
            .or_default();
        if let Some(open) = slots.get(&slot)
            && describes(&open.offer.meta, request, &host_id)
        {
            return Ok(wire::offer(&open.offer, request));
        }
        if is_full(slots, &slot) {
            return Err(IntakeError::TooManyOffers);
        }
        let (key, offer) = secret_seal::issue_offer(
            &host,
            &OfferRequest {
                thread_id,
                request_id,
                kind: request.kind.as_str(),
                delivery: request.delivery.map(SecretDelivery::as_str),
                canonical_origin: request.canonical_origin,
                now_ms,
                ttl_ms,
            },
        )?;
        let reply = wire::offer(&offer, request);
        let closes = Instant::now() + ttl;
        slots.insert(slot, OpenOffer { key, offer, closes });
        Ok(reply)
    }

    /// The decrypted answer, for the one envelope that uses the request up. A refusal before the burn leaves the offer
    /// open. From the burn on, the request is used whatever happens. Waits for the disk.
    pub fn receive(
        &self,
        submission: &Submission<'_>,
        ingress: &Ingress<'_>,
        now_ms: i64,
    ) -> Result<Zeroizing<Vec<u8>>, IntakeError> {
        let burn = self.ledger()?;
        let mut offers = self.lock();
        let (slot, sign_pub) = self.sender(ingress)?;
        let envelope = wire::envelope(submission.envelope)?;
        if envelope.device_id != slot.device {
            return Err(IntakeError::UnknownDevice);
        }
        let thread_id = submission.thread_id.as_str();
        let request_id = submission.request_id.as_str();
        let at = (thread_id.to_owned(), request_id.to_owned());
        let Some(open) = offers.get(&at).and_then(|slots| slots.get(&slot)) else {
            let used = burn.is_burned(request_id, thread_id, &envelope.meta.host_id)?;
            return Err(if used {
                IntakeError::AlreadyUsed
            } else {
                IntakeError::NotOpen
            });
        };
        if open.is_expired(now_ms) {
            return Err(IntakeError::Expired);
        }
        if open.offer.meta != envelope.meta {
            return Err(SealError::WrongRequest.into());
        }
        let verified = secret_seal::verify_envelope(envelope, &sign_pub)?;

        let meta = &open.offer.meta;
        let burned = burn.check_and_burn(
            &BurnId {
                request_id,
                thread_id,
                target_node_id: &meta.host_id,
                canonical_origin: meta.canonical_origin.as_deref(),
            },
            submission.scope,
            &BurnSource {
                device: &slot.device,
                key: &wire::hex(&verified.envelope().device_key_id),
                node: slot.node.as_deref(),
            },
            now_ms,
        );
        // The request is now used, or its state is unknown. Either way no key for it survives.
        let key = offers
            .remove(&at)
            .and_then(|mut slots| slots.remove(&slot))
            .map(|open| open.key);
        burned.map_err(|error| match error {
            IntakeError::LedgerUnavailable => IntakeError::BurnUncertain,
            other => other,
        })?;
        key.and_then(|key| secret_seal::open(key, &verified).ok())
            .ok_or(IntakeError::Unreadable)
    }

    /// Ends the open offers of a revoked phone or machine and blocks the values it sent. The caller then removes the
    /// values that [BurnLedger::awaiting_removal] lists. On an error the offers are gone and the values are not blocked.
    pub fn revoke(&self, source: RevokedSource<'_>, now_ms: i64) -> Result<usize, IntakeError> {
        let keep = |slot: &DeviceSlot| match source {
            RevokedSource::Device(id) => slot.node.is_some() || slot.device != id,
            RevokedSource::Node(id) => slot.node.as_deref() != Some(id),
        };
        let (mut offers, mut bound) = (self.lock(), self.lock_bound());
        keep_slots(&mut offers, keep);
        keep_slots(&mut bound, keep);
        self.ledger()?.revoke(source, now_ms)
    }

    fn drop_offers(&self, keep: impl Fn(&DeviceSlot) -> bool) {
        let (mut offers, mut bound) = (self.lock(), self.lock_bound());
        keep_slots(&mut offers, &keep);
        keep_slots(&mut bound, &keep);
    }

    fn sender(&self, ingress: &Ingress<'_>) -> Result<(DeviceSlot, [u8; 32]), IntakeError> {
        let (device, node, key) = match *ingress {
            Ingress::PairedDevice { id, noise_pub } => {
                (id, None, self.keys.device_sign_pub(id, noise_pub))
            }
            Ingress::Peer {
                node_id,
                proxied_hop,
                device_id,
                device_sign_pub,
            } => {
                if proxied_hop != 0 {
                    return Err(IntakeError::Forwarded);
                }
                if !self.may_be_member(node_id) {
                    return Err(IntakeError::UnknownDevice);
                }
                (
                    device_id,
                    Some(node_id.to_owned()),
                    Some(device_sign_pub.to_owned()),
                )
            }
        };
        let sign_pub = key
            .and_then(|key| wire::bytes::<32>(&key))
            .ok_or(IntakeError::UnknownDevice)?;
        let slot = DeviceSlot {
            device: device.to_owned(),
            node,
        };
        Ok((slot, sign_pub))
    }

    /// A panic drops its own offer at most, so the map stays usable.
    fn lock(&self) -> MutexGuard<'_, OpenOffers> {
        self.offers.lock().unwrap_or_else(|p| p.into_inner())
    }
}

impl OpenOffer {
    fn is_expired(&self, now_ms: i64) -> bool {
        self.offer.meta.expires_at <= now_ms || self.closes <= Instant::now()
    }
}

/// How long an offer made now is open: until the request ends, and never longer than the sealing module allows.
fn lifetime(expires_at: Option<i64>, now_ms: i64) -> Result<(i64, Duration), IntakeError> {
    let left = expires_at.map_or(MAX_TTL_MS, |at| at.saturating_sub(now_ms));
    let ttl_ms = left.min(MAX_TTL_MS);
    u64::try_from(ttl_ms)
        .ok()
        .filter(|ms| *ms > 0)
        .map(|ms| (ttl_ms, Duration::from_millis(ms)))
        .ok_or(IntakeError::Expired)
}

/// Whether one more device than these would be too many.
fn is_full<T>(slots: &HashMap<DeviceSlot, T>, slot: &DeviceSlot) -> bool {
    let from_node = slots.keys().filter(|open| open.node == slot.node).count();
    let full = slots.len() >= MAX_OFFERS_PER_REQUEST
        || (slot.node.is_some() && from_node >= MAX_OFFERS_PER_NODE);
    full && !slots.contains_key(slot)
}

fn keep_slots<K: Eq + std::hash::Hash, T>(
    offers: &mut HashMap<K, HashMap<DeviceSlot, T>>,
    keep: impl Fn(&DeviceSlot) -> bool,
) {
    for slots in offers.values_mut() {
        slots.retain(|slot, _| keep(slot));
    }
    offers.retain(|_, slots| !slots.is_empty());
}

fn drop_expired(offers: &mut OpenOffers, now_ms: i64) {
    for slots in offers.values_mut() {
        slots.retain(|_, open| !open.is_expired(now_ms));
    }
    offers.retain(|_, slots| !slots.is_empty());
}

fn describes(meta: &Meta, request: &IntakeRequest<'_>, host_id: &str) -> bool {
    meta.host_id == host_id
        && meta.kind == request.kind.as_str()
        && meta.delivery.as_deref() == request.delivery.map(SecretDelivery::as_str)
        && meta.canonical_origin.as_deref() == request.canonical_origin
}

#[cfg(test)]
mod burn_tests;
#[cfg(test)]
mod gate_tests;
#[cfg(test)]
mod tests;
