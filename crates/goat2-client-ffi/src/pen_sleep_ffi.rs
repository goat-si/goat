//! Sleep ingress v2 on the phone through UniFFI (Phase 2 L2-C-wire): the FFI side of `GoatPenRs.Sleep`
//! (`apps/mobile/modules/goat-pen-rs/ios/GoatPenRs+Sleep.swift`, `GoatPenRsSleep.kt`) over the pure core
//! `goat2_mobile_transport::svc::sleep` and its relay client.
//!
//! - Owners: native opens one owner per `GoatPenRsModule` instance (`OnCreate`) and closes it in `OnDestroy`. Closing
//!   stops every handle of the owner (zeroizing its key, queue and replay state) and cancels its requests, so a JS reload
//!   never leaves keys alive. Every call names its owner; a handle of another owner is unknown, and a create under a
//!   closed owner is refused with its new queue stopped.
//! - Every export is synchronous. Pull, ACK and post block on a current-thread runtime made for the call, raced against
//!   the handle's cancel (the owner's for post); native runs them on its own I/O pool, never on the JS thread.
//! - Keys, envelopes and payloads cross as unpadded base64url and results in the JSON shapes GoatPen's sleep functions
//!   return, so JS reads both backends alike. Errors carry the core's text and HTTP status only.

use std::collections::HashMap;
use std::future::Future;
use std::panic::AssertUnwindSafe;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::error::redact_error_message;
use goat2_mobile_transport::pen::identity::{
    PenIdentity, decode_b64url, decode_key_32, encode_b64url, fill_random,
};
use goat2_mobile_transport::svc::Cancel;
use goat2_mobile_transport::svc::sleep::client::{
    RelayTarget, SleepRelayError, ack_relay, post_sealed, pull_from_relay,
};
use goat2_mobile_transport::svc::sleep::{
    HARD_PAYLOAD_CAP, HARD_QUEUE_MAX_DEPTH, SIGNED_OVERHEAD, SleepError, SleepIngressQueue,
    seal_sleep_envelope, seal_sleep_envelope_signed,
};
use serde::Serialize;
use zeroize::Zeroizing;

/// The native `GoatPenRs.Sleep.version()` this library implements.
pub const PEN_SLEEP_FFI_VERSION: u32 = 1;
/// Live handles one owner may hold.
pub const MAX_SLEEP_HANDLES_PER_OWNER: usize = 64;
/// Live owners process-wide so leaked module instances cannot OOM the static registry.
pub const MAX_SLEEP_OWNERS: usize = 64;
/// Total live handles across all owners process-wide.
pub const MAX_TOTAL_SLEEP_HANDLES: usize = 512;
/// Relay calls (pull, ACK, post) one owner may have waiting at once; native threads blocked on the relay stay bounded.
pub const MAX_SLEEP_RELAY_CALLS_PER_OWNER: usize = 4;
const MAX_TIMEOUT_MS: u32 = 120_000;

/// Why a sleep call failed. Swift and Kotlin map each case to its own JS error code. The text field is `detail`: Kotlin's
/// Exception already owns `message`.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum PenSleepError {
    /// The input, the envelope, the trust, a lease or the relay refused the call; nothing internal is wrong.
    #[error("{detail}")]
    Refused { detail: String },
    /// The handle or its owner was stopped (or the call was cancelled by a stop).
    #[error("sleep ingress stopped: {detail}")]
    Stopped { detail: String },
    /// No such handle for this owner.
    #[error("unknown sleep ingress handle")]
    UnknownHandle,
    /// An internal fault (a panic, a poisoned lock, a failed randomness source): the services switch latches the group.
    #[error("sleep ingress internal fault: {detail}")]
    Fatal { detail: String },
}

type SleepResult<T> = Result<T, PenSleepError>;

fn refused(message: impl Into<String>) -> PenSleepError {
    PenSleepError::Refused {
        detail: message.into(),
    }
}

fn stopped(message: &str) -> PenSleepError {
    PenSleepError::Stopped {
        detail: message.into(),
    }
}

fn fatal(message: &str) -> PenSleepError {
    PenSleepError::Fatal {
        detail: message.into(),
    }
}

impl From<SleepError> for PenSleepError {
    fn from(e: SleepError) -> Self {
        match e {
            SleepError::Stopped => stopped("queue stopped"),
            SleepError::Entropy => fatal("randomness source failed"),
            other => refused(redact_error_message(&other.to_string())),
        }
    }
}

impl From<SleepRelayError> for PenSleepError {
    fn from(e: SleepRelayError) -> Self {
        match e {
            SleepRelayError::Sleep(inner) => inner.into(),
            SleepRelayError::Signing => fatal("signing failed"),
            other => refused(redact_error_message(&other.to_string())),
        }
    }
}

fn guard<T>(f: impl FnOnce() -> SleepResult<T>) -> SleepResult<T> {
    std::panic::catch_unwind(AssertUnwindSafe(f))
        .unwrap_or_else(|_| Err(fatal("panic caught at FFI boundary")))
}

struct Handle {
    owner: u64,
    queue: SleepIngressQueue,
    cancel: Cancel,
}

struct Owner {
    cancel: Cancel,
    relay_calls: Arc<AtomicUsize>,
}

/// One of an owner's relay call slots, given back when dropped.
struct RelayPermit(Arc<AtomicUsize>);

impl Drop for RelayPermit {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

fn relay_permit(owner: u64) -> SleepResult<RelayPermit> {
    let reg = registry()?;
    let calls = reg
        .owners
        .get(&owner)
        .map(|o| Arc::clone(&o.relay_calls))
        .ok_or_else(|| stopped("owner closed"))?;
    drop(reg);
    let taken = calls.fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| {
        (n < MAX_SLEEP_RELAY_CALLS_PER_OWNER).then_some(n + 1)
    });
    match taken {
        Ok(_) => Ok(RelayPermit(calls)),
        Err(_) => Err(refused(format!(
            "at most {MAX_SLEEP_RELAY_CALLS_PER_OWNER} sleep relay calls in flight per module"
        ))),
    }
}

#[derive(Default)]
struct Registry {
    next_owner: u64,
    owners: HashMap<u64, Owner>,
    handles: HashMap<String, Handle>,
}

fn registry() -> SleepResult<MutexGuard<'static, Registry>> {
    static REGISTRY: OnceLock<Mutex<Registry>> = OnceLock::new();
    REGISTRY
        .get_or_init(|| Mutex::new(Registry::default()))
        .lock()
        .map_err(|_| fatal("sleep registry lock poisoned"))
}

/// The queue and cancel of `owner`'s handle `handle_id`; the lock is released before the caller uses them.
fn lookup(owner: u64, handle_id: &str) -> SleepResult<(SleepIngressQueue, Cancel)> {
    let reg = registry()?;
    if !reg.owners.contains_key(&owner) {
        return Err(stopped("owner closed"));
    }
    match reg.handles.get(handle_id) {
        Some(h) if h.owner == owner => Ok((h.queue.clone(), h.cancel.clone())),
        _ => Err(PenSleepError::UnknownHandle),
    }
}

fn owner_cancel(owner: u64) -> SleepResult<Cancel> {
    let reg = registry()?;
    reg.owners
        .get(&owner)
        .map(|o| o.cancel.child())
        .ok_or_else(|| stopped("owner closed"))
}

fn new_handle_id() -> SleepResult<String> {
    let mut raw = [0u8; 16];
    fill_random(&mut raw).map_err(|_| fatal("randomness source failed"))?;
    Ok(encode_b64url(&raw))
}

/// Registers `queue` under `owner`, or stops it when the owner is closed or full.
fn register(owner: u64, queue: SleepIngressQueue) -> SleepResult<String> {
    let id = new_handle_id()?;
    let mut reg = registry()?;
    let refusal = match reg.owners.get(&owner) {
        None => Some(stopped("owner closed")),
        Some(_)
            if reg.handles.values().filter(|h| h.owner == owner).count()
                >= MAX_SLEEP_HANDLES_PER_OWNER =>
        {
            Some(refused(format!(
                "at most {MAX_SLEEP_HANDLES_PER_OWNER} sleep ingress handles per module"
            )))
        }
        Some(_) if reg.handles.len() >= MAX_TOTAL_SLEEP_HANDLES => Some(refused(format!(
            "at most {MAX_TOTAL_SLEEP_HANDLES} sleep ingress handles active"
        ))),
        Some(o) => {
            let cancel = o.cancel.child();
            reg.handles.insert(
                id.clone(),
                Handle {
                    owner,
                    queue: queue.clone(),
                    cancel,
                },
            );
            None
        }
    };
    drop(reg);
    match refusal {
        Some(e) => {
            queue.stop();
            Err(e)
        }
        None => Ok(id),
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

fn limits(max_depth: u32, max_payload: u32) -> SleepResult<(usize, usize)> {
    let depth = usize::try_from(max_depth).unwrap_or(usize::MAX);
    let payload = usize::try_from(max_payload).unwrap_or(usize::MAX);
    if !(1..=HARD_QUEUE_MAX_DEPTH).contains(&depth) {
        return Err(refused("maxDepth must be 1..256"));
    }
    if !(1..=HARD_PAYLOAD_CAP).contains(&payload) {
        return Err(refused("maxPayload must be 1..65536"));
    }
    Ok((depth, payload))
}

/// Unpadded base64url of at most `max_bytes` bytes; the length is checked before decoding.
fn decode_bounded(value: &str, max_bytes: usize, what: &str) -> SleepResult<Zeroizing<Vec<u8>>> {
    if value.len() > (max_bytes * 4).div_ceil(3) {
        return Err(refused(format!("{what} exceeds its size bound")));
    }
    decode_b64url(value)
        .map(Zeroizing::new)
        .map_err(|_| refused(format!("invalid base64url {what}")))
}

fn decode_envelope(value: &str) -> SleepResult<Zeroizing<Vec<u8>>> {
    if value.is_empty() {
        return Err(refused("empty envelope"));
    }
    decode_bounded(value, SIGNED_OVERHEAD + HARD_PAYLOAD_CAP, "envelope")
}

fn identity(noise_key_b64: &str) -> SleepResult<PenIdentity> {
    let key =
        Zeroizing::new(decode_key_32(noise_key_b64).map_err(|_| refused("invalid noise key"))?);
    PenIdentity::from_phone_noise_key(*key).map_err(|_| refused("invalid noise key"))
}

fn timeout(timeout_ms: u32) -> SleepResult<Duration> {
    if timeout_ms > MAX_TIMEOUT_MS {
        return Err(refused("timeoutMs must be at most 120000"));
    }
    Ok(Duration::from_millis(u64::from(timeout_ms)))
}

/// Runs one relay future to completion on a runtime made for this call. Native calls come from its own threads. A call
/// from a thread of a Tokio runtime is refused, one of its blocking pool too. On a worker the new runtime would panic,
/// and the panic would count as an internal fault.
fn block_on<T>(fut: impl Future<Output = T>) -> SleepResult<T> {
    if tokio::runtime::Handle::try_current().is_ok() {
        return Err(refused("called from inside an async runtime"));
    }
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| fatal("could not start the relay runtime"))?;
    Ok(rt.block_on(fut))
}

fn to_json<T: Serialize>(value: &T) -> SleepResult<String> {
    serde_json::to_string(value).map_err(|_| fatal("could not encode the result"))
}

/// A new handle: its id and keys (the private scalar is for keychain persistence; base64url).
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct PenSleepCreated {
    pub handle_id: String,
    pub public_key: String,
    pub private_key: String,
}

impl std::fmt::Debug for PenSleepCreated {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PenSleepCreated")
            .field("handle_id", &self.handle_id)
            .field("public_key", &self.public_key)
            .field("private_key", &"<redacted>")
            .finish()
    }
}

/// A restored handle.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PenSleepRestored {
    pub handle_id: String,
    pub public_key: String,
}

/// A reserved drain: settle `token` with [pen_sleep_settle_drain]. `json` is GoatPen's
/// `{items, rejectedCount, lastError}`.
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct PenSleepDrain {
    pub token: u64,
    pub json: String,
}

impl std::fmt::Debug for PenSleepDrain {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PenSleepDrain")
            .field("token", &self.token)
            .field("json_len", &self.json.len())
            .finish()
    }
}

/// A relay pull: `delivery` undoes its leases with [pen_sleep_release_delivery]. `json` is GoatPen's
/// `{items, rejectedIds, rejectedCount, lastError, nextCursor, hasMore, ackedCount, ackError}`.
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct PenSleepPull {
    pub delivery: u64,
    pub json: String,
}

impl std::fmt::Debug for PenSleepPull {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PenSleepPull")
            .field("delivery", &self.delivery)
            .field("json_len", &self.json.len())
            .finish()
    }
}

#[uniffi::export]
pub fn pen_sleep_ffi_version() -> u32 {
    PEN_SLEEP_FFI_VERSION
}

/// A new owner (one per native module instance). Ids are never reused.
#[uniffi::export]
pub fn pen_sleep_owner_open() -> Result<u64, PenSleepError> {
    guard(|| {
        let mut reg = registry()?;
        if reg.owners.len() >= MAX_SLEEP_OWNERS {
            return Err(refused(format!(
                "at most {MAX_SLEEP_OWNERS} sleep ingress owners active"
            )));
        }
        reg.next_owner = reg.next_owner.saturating_add(1);
        let id = reg.next_owner;
        reg.owners.insert(
            id,
            Owner {
                cancel: Cancel::new(),
                relay_calls: Arc::new(AtomicUsize::new(0)),
            },
        );
        Ok(id)
    })
}

/// Closes an owner: cancels its requests and stops (zeroizes) every handle it holds. Returns how many it stopped.
#[uniffi::export]
pub fn pen_sleep_owner_close(owner: u64) -> Result<u32, PenSleepError> {
    guard(|| {
        let mut reg = registry()?;
        let Some(o) = reg.owners.remove(&owner) else {
            return Ok(0);
        };
        let ids: Vec<String> = reg
            .handles
            .iter()
            .filter(|(_, h)| h.owner == owner)
            .map(|(id, _)| id.clone())
            .collect();
        let queues: Vec<SleepIngressQueue> = ids
            .iter()
            .filter_map(|id| reg.handles.remove(id).map(|h| h.queue))
            .collect();
        drop(reg);
        o.cancel.cancel();
        for q in &queues {
            q.stop();
        }
        Ok(u32::try_from(queues.len()).unwrap_or(u32::MAX))
    })
}

#[uniffi::export]
pub fn pen_sleep_create(
    owner: u64,
    max_depth: u32,
    max_payload: u32,
) -> Result<PenSleepCreated, PenSleepError> {
    guard(|| {
        let (depth, payload) = limits(max_depth, max_payload)?;
        let queue = SleepIngressQueue::generate(depth, payload)?;
        let keys = queue
            .private_key()
            .zip(queue.public_key_b64())
            .map(|(private, public)| (encode_b64url(private.as_ref()), public));
        let Some((private_key, public_key)) = keys else {
            queue.stop();
            return Err(fatal("new queue has no key"));
        };
        let handle_id = register(owner, queue)?;
        Ok(PenSleepCreated {
            handle_id,
            public_key,
            private_key,
        })
    })
}

/// Restores a handle from a legacy 32-byte scalar or an exported v2 state (base64url), as GoatPen does.
#[uniffi::export]
pub fn pen_sleep_restore(
    owner: u64,
    state_b64: String,
    max_depth: u32,
    max_payload: u32,
) -> Result<PenSleepRestored, PenSleepError> {
    let state_b64 = Zeroizing::new(state_b64);
    guard(|| {
        let (depth, payload) = limits(max_depth, max_payload)?;
        let state = decode_bounded(
            &state_b64,
            goat2_mobile_transport::svc::sleep::MAX_STATE_BYTES,
            "sleep ingress state",
        )?;
        let queue = SleepIngressQueue::from_state(&state, depth, payload, now_ms())?;
        let Some(public_key) = queue.public_key_b64() else {
            queue.stop();
            return Err(fatal("restored queue has no key"));
        };
        let handle_id = register(owner, queue)?;
        Ok(PenSleepRestored {
            handle_id,
            public_key,
        })
    })
}

/// The handle's state v2 (private key and replay record), base64url. Store it securely.
#[uniffi::export]
pub fn pen_sleep_export_state(owner: u64, handle_id: String) -> Result<String, PenSleepError> {
    guard(|| {
        let (queue, _) = lookup(owner, &handle_id)?;
        let state = queue.export_state(now_ms())?;
        Ok(encode_b64url(&state))
    })
}

pub fn pen_sleep_set_lease_duration(
    owner: u64,
    handle_id: String,
    duration_ms: i64,
) -> Result<(), PenSleepError> {
    guard(|| {
        Ok(lookup(owner, &handle_id)?
            .0
            .set_lease_duration_ms(duration_ms)?)
    })
}

pub fn pen_sleep_release_lease(
    owner: u64,
    handle_id: String,
    digest: String,
) -> Result<(), PenSleepError> {
    guard(|| Ok(lookup(owner, &handle_id)?.0.release_lease(&digest)?))
}

/// Releases the unacknowledged leases of one pull (undo of a retired result). Returns how many.
pub fn pen_sleep_release_delivery(
    owner: u64,
    handle_id: String,
    delivery: u64,
) -> Result<u32, PenSleepError> {
    guard(|| {
        let n = lookup(owner, &handle_id)?.0.release_delivery(delivery)?;
        Ok(u32::try_from(n).unwrap_or(u32::MAX))
    })
}

/// Trusts a sender by its nodeId and Ed25519 key together; a nodeId that is not the hash of the key is refused.
#[uniffi::export]
pub fn pen_sleep_pin_sender(
    owner: u64,
    handle_id: String,
    node_id: String,
    sign_pub_b64: String,
) -> Result<(), PenSleepError> {
    guard(|| {
        let (queue, _) = lookup(owner, &handle_id)?;
        let key = decode_key_32(&sign_pub_b64).map_err(|_| refused("invalid sender key"))?;
        Ok(queue.pin_sender(&node_id, &key)?)
    })
}

pub fn pen_sleep_set_require_auth(
    owner: u64,
    handle_id: String,
    require: bool,
) -> Result<(), PenSleepError> {
    guard(|| {
        Ok(lookup(owner, &handle_id)?
            .0
            .require_authenticated_sender(require)?)
    })
}

/// Buffers an envelope; returns its enqueue sequence for [pen_sleep_withdraw].
#[uniffi::export]
pub fn pen_sleep_enqueue(
    owner: u64,
    handle_id: String,
    envelope_b64: String,
) -> Result<u64, PenSleepError> {
    guard(|| {
        let (queue, _) = lookup(owner, &handle_id)?;
        let envelope = decode_envelope(&envelope_b64)?;
        Ok(queue.enqueue_tracked(&envelope)?)
    })
}

/// Removes the envelope buffered under `seq` (undo of a retired enqueue).
#[uniffi::export]
pub fn pen_sleep_withdraw(owner: u64, handle_id: String, seq: u64) -> Result<bool, PenSleepError> {
    guard(|| Ok(lookup(owner, &handle_id)?.0.withdraw(seq)?))
}

/// Verifies and opens one envelope; returns the payload, base64url.
#[uniffi::export]
pub fn pen_sleep_open(
    owner: u64,
    handle_id: String,
    envelope_b64: String,
) -> Result<String, PenSleepError> {
    guard(|| {
        let (queue, _) = lookup(owner, &handle_id)?;
        let opened = queue.open_sealed_b64(&envelope_b64)?;
        Ok(encode_b64url(&opened.payload))
    })
}

#[derive(Serialize)]
struct DrainJson<'a> {
    items: Vec<String>,
    #[serde(rename = "rejectedCount")]
    rejected_count: usize,
    #[serde(rename = "lastError")]
    last_error: &'a str,
}

/// Opens every buffered envelope and reserves them until [pen_sleep_settle_drain].
#[uniffi::export]
pub fn pen_sleep_drain(owner: u64, handle_id: String) -> Result<PenSleepDrain, PenSleepError> {
    guard(|| {
        let (queue, _) = lookup(owner, &handle_id)?;
        let (token, res) = queue.drain_reserved()?;
        let last_error = res.last_error.map(|e| e.to_string()).unwrap_or_default();
        let json = to_json(&DrainJson {
            items: res
                .items
                .iter()
                .map(|i| encode_b64url(&i.payload))
                .collect(),
            rejected_count: res.rejected,
            last_error: &last_error,
        });
        if json.is_err() {
            let _ = queue.settle_drain(token, false);
        }
        Ok(PenSleepDrain { token, json: json? })
    })
}

/// Commits (drops) or rolls back (requeues in order) a reserved drain. False when already settled.
#[uniffi::export]
pub fn pen_sleep_settle_drain(
    owner: u64,
    handle_id: String,
    token: u64,
    commit: bool,
) -> Result<bool, PenSleepError> {
    guard(|| Ok(lookup(owner, &handle_id)?.0.settle_drain(token, commit)?))
}

#[derive(Serialize)]
struct PullItemJson {
    id: String,
    payload: String,
    #[serde(rename = "senderPub")]
    sender_pub: String,
    #[serde(rename = "envelopeDigest")]
    envelope_digest: String,
}

#[derive(Serialize)]
struct PullJson {
    items: Vec<PullItemJson>,
    #[serde(rename = "rejectedIds")]
    rejected_ids: Vec<String>,
    #[serde(rename = "rejectedCount")]
    rejected_count: usize,
    #[serde(rename = "lastError")]
    last_error: String,
    #[serde(rename = "nextCursor")]
    next_cursor: String,
    #[serde(rename = "hasMore")]
    has_more: bool,
    #[serde(rename = "ackedCount")]
    acked_count: usize,
    #[serde(rename = "ackError")]
    ack_error: String,
}

/// Pulls, verifies, opens and leases a relay batch (blocking; cancelled by a stop of the handle or its owner).
// discipline-allow: suppression-reason the export takes GoatPen pullSleepIngressFromRelay's arguments plus the owner
#[allow(clippy::too_many_arguments)]
#[uniffi::export]
pub fn pen_sleep_pull_json(
    owner: u64,
    handle_id: String,
    noise_key_b64: String,
    base_url: String,
    account_id: String,
    device_id: String,
    cursor: String,
    limit: u32,
    auto_ack: bool,
    timeout_ms: u32,
) -> Result<PenSleepPull, PenSleepError> {
    let noise_key_b64 = Zeroizing::new(noise_key_b64);
    guard(|| {
        let (queue, cancel) = lookup(owner, &handle_id)?;
        let id = identity(&noise_key_b64)?;
        let target = RelayTarget::new(&base_url, &account_id, &device_id)?;
        let limit = usize::try_from(limit).unwrap_or(usize::MAX);
        let _permit = relay_permit(owner)?;
        let pull = block_on(pull_from_relay(
            &queue,
            &id,
            &target,
            &cursor,
            limit,
            auto_ack,
            timeout(timeout_ms)?,
            &cancel,
        ))??;
        let batch = pull.batch;
        let json = to_json(&PullJson {
            items: batch
                .items
                .iter()
                .map(|i| PullItemJson {
                    id: i.id.clone(),
                    payload: encode_b64url(&i.payload),
                    sender_pub: encode_b64url(&i.sender.sign_pub),
                    envelope_digest: i.digest.clone(),
                })
                .collect(),
            rejected_ids: batch.rejected_ids.clone(),
            rejected_count: batch.rejected,
            last_error: batch.last_error.clone().unwrap_or_default(),
            next_cursor: pull.next_cursor,
            has_more: pull.has_more,
            acked_count: pull.acked,
            ack_error: pull.ack_error.unwrap_or_default(),
        });
        if json.is_err() {
            let _ = queue.release_delivery(batch.delivery);
        }
        Ok(PenSleepPull {
            delivery: batch.delivery,
            json: json?,
        })
    })
}

/// Acknowledges delivered digests (comma-separated) of this handle (blocking). Returns how many were sent.
// discipline-allow: suppression-reason the export takes GoatPen ackSleepIngressRelayV2's arguments plus the owner
#[allow(clippy::too_many_arguments)]
pub fn pen_sleep_ack(
    owner: u64,
    handle_id: String,
    noise_key_b64: String,
    base_url: String,
    account_id: String,
    device_id: String,
    digest_csv: String,
    timeout_ms: u32,
) -> Result<u32, PenSleepError> {
    let noise_key_b64 = Zeroizing::new(noise_key_b64);
    guard(|| {
        let (queue, cancel) = lookup(owner, &handle_id)?;
        let id = identity(&noise_key_b64)?;
        let target = RelayTarget::new(&base_url, &account_id, &device_id)?;
        let _permit = relay_permit(owner)?;
        let sent = block_on(ack_relay(
            &queue,
            &id,
            &target,
            &digest_csv,
            timeout(timeout_ms)?,
            &cancel,
        ))??;
        Ok(u32::try_from(sent).unwrap_or(u32::MAX))
    })
}

#[derive(Serialize)]
struct PostJson {
    #[serde(rename = "envelopeId")]
    envelope_id: String,
    #[serde(rename = "statusCode")]
    status_code: u16,
    #[serde(rename = "queuedAtMs")]
    queued_at_ms: i64,
}

/// Posts a sealed envelope to the device's relay queue (blocking; cancelled when the owner closes).
pub fn pen_sleep_post_json(
    owner: u64,
    noise_key_b64: String,
    base_url: String,
    account_id: String,
    device_id: String,
    envelope_b64: String,
    timeout_ms: u32,
) -> Result<String, PenSleepError> {
    let noise_key_b64 = Zeroizing::new(noise_key_b64);
    let envelope_b64 = Zeroizing::new(envelope_b64);
    guard(|| {
        let cancel = owner_cancel(owner)?;
        let id = identity(&noise_key_b64)?;
        let target = RelayTarget::new(&base_url, &account_id, &device_id)?;
        let envelope = decode_envelope(&envelope_b64)?;
        let _permit = relay_permit(owner)?;
        let post = block_on(post_sealed(
            &id,
            &target,
            &envelope,
            timeout(timeout_ms)?,
            &cancel,
        ))??;
        to_json(&PostJson {
            envelope_id: post.envelope_id,
            status_code: post.status_code,
            queued_at_ms: post.queued_at_ms,
        })
    })
}

/// Seals a v1 (unsigned) envelope to a 65-byte P-256 key.
pub fn pen_sleep_seal(
    recipient_pub_b64: String,
    plaintext_b64: String,
) -> Result<String, PenSleepError> {
    let plaintext_b64 = Zeroizing::new(plaintext_b64);
    guard(|| {
        let recipient = decode_bounded(&recipient_pub_b64, 65, "recipient key")?;
        let plaintext = decode_bounded(&plaintext_b64, HARD_PAYLOAD_CAP, "plaintext")?;
        Ok(encode_b64url(&seal_sleep_envelope(&recipient, &plaintext)?))
    })
}

/// Seals a v2 envelope signed with the phone identity's Ed25519 key.
#[uniffi::export]
pub fn pen_sleep_seal_signed(
    recipient_pub_b64: String,
    noise_key_b64: String,
    plaintext_b64: String,
) -> Result<String, PenSleepError> {
    let noise_key_b64 = Zeroizing::new(noise_key_b64);
    let plaintext_b64 = Zeroizing::new(plaintext_b64);
    guard(|| {
        let recipient = decode_bounded(&recipient_pub_b64, 65, "recipient key")?;
        let id = identity(&noise_key_b64)?;
        let plaintext = decode_bounded(&plaintext_b64, HARD_PAYLOAD_CAP, "plaintext")?;
        Ok(encode_b64url(&seal_sleep_envelope_signed(
            &recipient, &id, &plaintext,
        )?))
    })
}

/// Stops a handle: zeroizes it and cancels its requests. False when the owner holds no such handle.
pub fn pen_sleep_stop(owner: u64, handle_id: String) -> Result<bool, PenSleepError> {
    guard(|| {
        let mut reg = registry()?;
        let owned = reg
            .handles
            .get(&handle_id)
            .is_some_and(|h| h.owner == owner);
        let handle = if owned {
            reg.handles.remove(&handle_id)
        } else {
            None
        };
        drop(reg);
        Ok(match handle {
            Some(h) => {
                h.cancel.cancel();
                h.queue.stop();
                true
            }
            None => false,
        })
    })
}

#[cfg(test)]
mod hardening_tests {
    use super::*;

    #[test]
    fn sleep_records_redact_private_keys_and_payloads_in_debug() {
        let created = PenSleepCreated {
            handle_id: "h-1".into(),
            public_key: "PUB_KEY_VISIBLE".into(),
            private_key: "SUPER_SECRET_SLEEP_PRIVATE_KEY_999".into(),
        };
        let dbg = format!("{created:?}");
        assert!(dbg.contains("PUB_KEY_VISIBLE"));
        assert!(!dbg.contains("SUPER_SECRET_SLEEP_PRIVATE_KEY_999"));

        let drain = PenSleepDrain {
            token: 7,
            json: r#"{"items":["PLAINTEXT_SECRET_888"]}"#.into(),
        };
        assert!(!format!("{drain:?}").contains("PLAINTEXT_SECRET_888"));

        let pull = PenSleepPull {
            delivery: 9,
            json: r#"{"items":["PULL_SECRET_777"]}"#.into(),
        };
        assert!(!format!("{pull:?}").contains("PULL_SECRET_777"));
    }

    #[test]
    fn sleep_owner_registry_enforces_hard_cap_and_reclaims_on_close() {
        let mut opened = Vec::new();
        let mut hit_cap = false;
        for _ in 0..=MAX_SLEEP_OWNERS {
            match pen_sleep_owner_open() {
                Ok(id) => opened.push(id),
                Err(PenSleepError::Refused { .. }) => {
                    hit_cap = true;
                    break;
                }
                Err(other) => panic!("unexpected error: {other:?}"),
            }
        }
        for id in opened {
            let _ = pen_sleep_owner_close(id);
        }
        assert!(
            hit_cap,
            "pen_sleep_owner_open must refuse once MAX_SLEEP_OWNERS ({MAX_SLEEP_OWNERS}) are active"
        );
    }
}
