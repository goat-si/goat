//! Secure-input answers behind one-use refs (stage 1).
//!
//! Port of GOAT v1 `apps/server/src/secrets/SecretRequests.ts` @ 916b5ccc1b2. A person's answer is
//! stored on this machine under a ref the asking tool reads; the thread records only the request's
//! status. A ref is used once, expires after 24 hours (:40), works only in the scope it was entered
//! for (v1 project, :371), and a ref saved for a sign-in page fills only that page's origin
//! (:397-406). Login and card items are bound to the asking thread too (:462-470) and are handed
//! only to a fill callback, never returned. A `file` request moves its value to an owner-only file
//! for the agent's own shell (:543-596).
//!
//! What reaches the thread (and so `goat.jsonl`, the model and every client) goes through
//! [SecretRequestLedger::record], whose only input is the value-free [SecretRequest]. Values live in
//! [SecretValue], [LoginItem], [CardDetails] and [AuthenticatorSetup], whose `Debug` is redacted, and
//! no log line or error text carries one.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use async_trait::async_trait;
use goat2_contracts::{
    CardDetails, RequestId, SecretDelivery, SecretReference, SecretRequest, SecretRequestAnswer,
    SecretRequestAnswerInput, SecretRequestFailureReason as Reason, SecretRequestKind,
    SecretRequestStatus, ThreadId, normalize_card_details,
};
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use tracing::Instrument;

use super::authenticator::{AuthenticatorSetup, parse_setup_key};
use super::store::{SecretStore, StoreError, write_exclusive};

const SECRET_REF_PREFIX: &str = "secret-ref:";
/// v1 `SECRET_REF_TTL_MS` (:40).
pub const SECRET_REF_TTL_MS: i64 = 24 * 60 * 60 * 1000;
/// v1 `SIGN_IN_SECRET_MIN_LENGTH` (`secretRequest.ts:110-111`), in UTF-16 units like v1.
pub const SIGN_IN_SECRET_MIN_LENGTH: usize = 4;
/// A login with an authenticator keeps its code for ten minutes after the login fill (:497-504).
const CODE_AFTER_LOGIN_MS: i64 = 10 * 60 * 1000;
/// Complete code fills before the code item is spent: three (:506).
const CODE_EXTRA_FILLS: u32 = 2;
/// v1 `secretResolver.ts:11-12`: provider reads at once, and waiting behind them.
const MAX_ACTIVE_READS: usize = 8;
const MAX_WAITING_READS: usize = 128;
const SALT_NAME: &str = "secret-request-salt";

/// A one-use pointer to a stored answer, `secret-ref:<32 hex>` (v1 `REF_PATTERN`, :39). The asking
/// tool hands it on; it is not the value.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SecretRef(String);

impl SecretRef {
    /// Any string; [SecretRequests] refuses one that does not match the pattern (`invalid_ref`).
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    fn hex(&self) -> Option<&str> {
        let hex = self.0.strip_prefix(SECRET_REF_PREFIX)?;
        (hex.len() == 32 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
            .then_some(hex)
    }

    fn store_name(&self) -> Option<String> {
        self.hex().map(|hex| format!("secret-request-{hex}"))
    }

    /// Whether this is a ref this service could have minted (`secret-ref:` and 32 lowercase hex).
    pub fn is_well_formed(&self) -> bool {
        self.hex().is_some()
    }

    /// Whether the text claims to be a host secret ref (the prefix alone), well formed or not.
    pub fn has_ref_prefix(value: &str) -> bool {
        value.starts_with(SECRET_REF_PREFIX)
    }
}

impl std::fmt::Display for SecretRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// A secret value on its way to the one place it is used. `Debug` is redacted.
#[derive(Clone, PartialEq, Eq)]
pub struct SecretValue(String);

impl SecretValue {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn expose(&self) -> &str {
        &self.0
    }

    pub fn into_inner(self) -> String {
        self.0
    }
}

impl std::fmt::Debug for SecretValue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SecretValue(<redacted>)")
    }
}

/// v1 `LoginItem` (:74-78).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoginItem {
    pub username: String,
    pub password: String,
}

impl std::fmt::Debug for LoginItem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("LoginItem(<redacted>)")
    }
}

/// v1 `CardItem` (:79-89), the stored form of [CardDetails].
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CardItem {
    number: String,
    expiry_month: String,
    expiry_year: String,
    cvc: String,
    name: String,
}

/// v1 `LoginDelivery` (:93): what a fill achieved.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LoginDelivery {
    None,
    Partial,
    Complete,
    Uncertain,
}

/// v1 `SecretRequestError` (`secretRequest.ts:113-123`): a reason and v1's fixed message. Carries no
/// cause, so neither its text nor its `Debug` can quote a value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SecretRequestError {
    pub reason: Reason,
}

impl SecretRequestError {
    pub fn new(reason: Reason) -> Self {
        Self { reason }
    }
}

impl From<Reason> for SecretRequestError {
    fn from(reason: Reason) -> Self {
        Self { reason }
    }
}

/// v1 `SECRET_REQUEST_FAILURE_MESSAGES` (`secretRequest.ts:63-91`), verbatim; v1's
/// `goatCallText("handoff.create")` reads `goat_handoff_create`.
pub fn failure_message(reason: &Reason) -> &'static str {
    match reason {
        Reason::AnswerMismatch => "The answer does not match the requested kind.",
        Reason::LoginRef => "This login item requires the login fill tool.",
        Reason::CardRef => "This card item requires the card fill tool.",
        Reason::InvalidCard => "The card details are invalid.",
        Reason::InvalidAuthenticatorSetupKey => "The authenticator setup key is invalid.",
        Reason::LoadFailed => "Could not load the secret request.",
        Reason::NotFound => "This secret request no longer exists.",
        Reason::AlreadyAnswered => "This secret request was already answered.",
        Reason::AgentStopped => "The agent that asked has stopped, so this secret can't be used.",
        Reason::StoreFailed => "Could not store the secret.",
        Reason::ReferenceUnreadable => {
            "Could not read the secret from its provider. Unlock it and try again, or enter the value."
        }
        Reason::RecordFailed => "Saved the secret, but could not update the request.",
        Reason::InvalidRef => "That secretRef is not valid.",
        Reason::ReadFailed => "Could not read the secret.",
        Reason::RefUnavailable => {
            "That secretRef was already used or does not exist. Ask the user again with goat_handoff_create."
        }
        Reason::RefExpired => {
            "That secretRef expired. Ask the user again with goat_handoff_create."
        }
        Reason::ConsumeFailed => "Could not use that secretRef. Try again.",
        Reason::NotAFileRequest => {
            "The user did not save this secret for shell use. Ask again with goat_handoff_create and delivery: \"file\"."
        }
        Reason::OriginRequired => {
            "That secretRef was not saved for a sign-in page. Ask again with origin set to the page's origin."
        }
        Reason::OriginMismatch => {
            "That secretRef is for another site, so nothing was filled. It still works on its own site."
        }
        Reason::OriginBound => {
            "That secretRef is for a sign-in page. Use it with goat_preview_fill_secret on that site."
        }
        Reason::TooShortForSignIn => "A sign-in password needs at least 4 characters.",
        Reason::Unknown(_) => "The secret request failed.",
    }
}

impl std::fmt::Display for SecretRequestError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(failure_message(&self.reason))
    }
}

impl std::error::Error for SecretRequestError {}

/// A failure of [SecretRequests::use_login] and its siblings: the request's own, or the fill's.
/// `Debug` never shows the fill's error, which may carry the value it was given.
pub enum UseError<E> {
    Secret(SecretRequestError),
    Fill(E),
}

impl<E> std::fmt::Debug for UseError<E> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Secret(error) => f.debug_tuple("Secret").field(error).finish(),
            Self::Fill(_) => f.write_str("Fill(<redacted>)"),
        }
    }
}

impl<E> From<SecretRequestError> for UseError<E> {
    fn from(error: SecretRequestError) -> Self {
        Self::Secret(error)
    }
}

impl<E> UseError<E> {
    /// The request's reason, when the failure is the request's.
    pub fn reason(&self) -> Option<&Reason> {
        match self {
            Self::Secret(error) => Some(&error.reason),
            Self::Fill(_) => None,
        }
    }
}

/// The thread's side failed (v1 `getThreadRecords` / `dispatch` errors). Carries no value.
#[derive(Debug, Clone, thiserror::Error)]
#[error("{0}")]
pub struct LedgerError(pub String);

/// A request as the thread holds it (v1 `getThreadRecords(threadId, ["runs", "turnItems"])`).
#[derive(Debug, Clone)]
pub struct LedgerRequest {
    pub request: SecretRequest,
    /// The turn that asked is still running (v1 :217-220: run found and not terminal).
    pub asker_active: bool,
}

/// The thread's record of secret requests: in the host, the thread store and `goat.jsonl`.
#[async_trait]
pub trait SecretRequestLedger: Send + Sync {
    /// The request `request_id` of `thread_id`, if it exists.
    async fn load(
        &self,
        thread_id: &ThreadId,
        request_id: &RequestId,
    ) -> Result<Option<LedgerRequest>, LedgerError>;
    /// The scope refs from this thread are bound to (v1 `thread.projectId`).
    async fn scope(&self, thread_id: &ThreadId) -> Result<String, LedgerError>;
    /// Records the request with its new `status` (v1 `secret_request.record`, :283-299). The
    /// request carries no value. Idempotent per request and status (v1 command id
    /// `secret-request:<id>:<status>`); a request no longer pending keeps its status.
    async fn record(
        &self,
        thread_id: &ThreadId,
        request: &SecretRequest,
    ) -> Result<(), LedgerError>;
}

/// Stage 2: reads a password manager reference (v1 `resolveSecret`, `secretResolver.ts:50-60`).
#[async_trait]
pub trait ReferenceReader: Send + Sync {
    async fn read(&self, reference: &SecretReference) -> Result<SecretValue, ()>;

    /// A reader that takes the process-wide read gate inside its own read (today only
    /// [super::OnePasswordReader], so calling it directly cannot bypass the gate). When this is
    /// [Some], [read_reference] and secure-input answers read through *that* reader, without
    /// taking the gate a second time; the implementing reader's own [Self::read] is not called, so
    /// forwarding a gated reader here only delegates to it (review: no transferable token).
    fn admitted_reader(&self) -> Option<&super::OnePasswordReader> {
        None
    }
}

/// Milliseconds since the Unix epoch.
pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

pub fn system_clock() -> Clock {
    Arc::new(|| chrono::Utc::now().timestamp_millis())
}

/// v1 `withSecretReadAdmission` (`secretResolver.ts:16-48`): eight provider reads at a time, up
/// to 128 waiting, more are refused.
pub struct ReadAdmission {
    active: tokio::sync::Semaphore,
    waiting: AtomicUsize,
}

impl ReadAdmission {
    pub fn new() -> Self {
        Self {
            active: tokio::sync::Semaphore::new(MAX_ACTIVE_READS),
            waiting: AtomicUsize::new(0),
        }
    }

    pub async fn read(
        &self,
        reader: &dyn ReferenceReader,
        reference: &SecretReference,
    ) -> Result<SecretValue, ()> {
        // A reader that admits itself takes the gate inside its own read; taking it here too
        // could hold eight outer slots while waiting for an inner one.
        if let Some(admitted) = reader.admitted_reader() {
            return admitted.read(reference).await;
        }
        let permit = match self.active.try_acquire() {
            Ok(permit) => permit,
            Err(_) => {
                if self.waiting.fetch_add(1, Ordering::SeqCst) >= MAX_WAITING_READS {
                    self.waiting.fetch_sub(1, Ordering::SeqCst);
                    return Err(());
                }
                // Counted out on drop too, so an answer cancelled while it waits frees its place
                // (v1 removes an aborted waiter, secretResolver.ts:22-27).
                let waiting = Waiting(&self.waiting);
                let permit = self.active.acquire().await;
                drop(waiting);
                permit.map_err(|_| ())?
            }
        };
        let value = reader.read(reference).await;
        drop(permit);
        value
    }
}

struct Waiting<'a>(&'a AtomicUsize);

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// A stored answer not yet recorded and confirmed: removed when dropped armed (an error return,
/// or the answer's future dropped mid-await).
struct UnconfirmedValue<'a> {
    service: &'a SecretRequests,
    name: &'a str,
    armed: bool,
}

impl Drop for UnconfirmedValue<'_> {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        // Under the consume lock, and only while the value is still unconfirmed: a value another
        // answer confirmed is never removed here (final review 7).
        let _guard = self.service.lock();
        let still_unconfirmed = match self.service.store.get(self.name) {
            Ok(Some(bytes)) => serde_json::from_slice::<StoredSecret>(&bytes)
                .map_or(true, |stored| stored.unconfirmed == Some(true)),
            Ok(None) => false,
            Err(_) => true,
        };
        if still_unconfirmed {
            self.service.remove_logged(self.name);
        }
    }
}

/// The per-request answer lock (see [SecretRequests::answer]). Process-wide and keyed by the
/// value's store name, which includes the store's salt, so services sharing a store share it.
/// An entry lives only while an answer holds or waits for it.
struct AnswerSlot {
    name: String,
    lock: Arc<tokio::sync::Mutex<()>>,
}

fn answer_slots() -> &'static Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>> {
    static SLOTS: std::sync::OnceLock<Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>> =
        std::sync::OnceLock::new();
    SLOTS.get_or_init(Default::default)
}

impl AnswerSlot {
    fn take(name: String) -> Self {
        let lock = answer_slots()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .entry(name.clone())
            .or_default()
            .clone();
        Self { name, lock }
    }
}

impl Drop for AnswerSlot {
    fn drop(&mut self) {
        let mut slots = answer_slots()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        // The map's and this slot's handles only: nobody else holds or waits for it.
        if Arc::strong_count(&self.lock) == 2 {
            slots.remove(&self.name);
        }
    }
}

/// The stored envelope (v1 `StoredSecret`, :52-73). `Debug` is redacted.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredSecret {
    /// v1 `projectId`: [SecretRequestLedger::scope].
    scope: String,
    value: String,
    saved_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    origin: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    login_thread_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    card_thread_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    login_in_flight: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    login_consumed: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    code_setup: Option<AuthenticatorSetup>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    code_fills: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    code_expires_at: Option<i64>,
    /// Written by an answer before it is recorded; cleared only by that answer once the request
    /// reads back saved with its asker active. Until then the value is not usable: no ref, no
    /// use, no fill, no file (final review 7).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    unconfirmed: Option<bool>,
}

impl std::fmt::Debug for StoredSecret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("StoredSecret(<redacted>)")
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Reserved {
    Login,
    Card,
    Code,
    Secret,
    Device,
}

/// Where a fill goes: the ref, the thread filling, and the page's origin.
#[derive(Debug, Clone, Copy)]
pub struct FillTarget<'a> {
    pub secret_ref: &'a SecretRef,
    pub thread_id: &'a ThreadId,
    pub origin: &'a str,
}

/// The `secrets` host module's request service (v1 `SecretRequests` service, :95-142).
pub struct SecretRequests {
    store: Arc<dyn SecretStore>,
    ledger: Arc<dyn SecretRequestLedger>,
    reader: Option<Arc<dyn ReferenceReader>>,
    /// Process-wide, as v1's module-level limits (`secretResolver.ts:11-14`).
    admission: Arc<ReadAdmission>,
    salt: String,
    files_dir: Option<PathBuf>,
    /// v1 `consumeLock` (:345-346). Held only around store calls, never across an await or a
    /// fill, so a held login fill never blocks another ref (v1 test "a held login fill does not
    /// block an unrelated secret"). The store's own lock ([SecretStore::consume_lock]), so every
    /// service sharing a store shares it and two instances never hand one ref out twice.
    consume_lock: Arc<Mutex<()>>,
    now: Clock,
}

impl std::fmt::Debug for SecretRequests {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SecretRequests").finish_non_exhaustive()
    }
}

fn utf16_len(value: &str) -> usize {
    value.encode_utf16().count()
}

fn is_js_space(c: char) -> bool {
    matches!(
        c,
        '\u{9}' | '\u{a}' | '\u{b}' | '\u{c}' | '\u{d}' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200a}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202f}'
                | '\u{205f}'
                | '\u{3000}'
                | '\u{feff}'
    )
}

/// v1 `normalizeSecretOrigin` (`secretRequest.ts:100-108`): the http(s) origin of a URL or origin
/// string, or `None`.
pub fn normalize_secret_origin(value: &str) -> Option<String> {
    let url = url::Url::parse(value.trim_matches(is_js_space)).ok()?;
    matches!(url.scheme(), "https" | "http").then(|| url.origin().ascii_serialization())
}

impl SecretRequests {
    /// Opens the service and sweeps expired values once (v1 :144-155, :643). Run [Self::sweep]
    /// hourly after that (v1 :644-648).
    pub fn new(
        store: Arc<dyn SecretStore>,
        ledger: Arc<dyn SecretRequestLedger>,
        reader: Option<Arc<dyn ReferenceReader>>,
        now: Clock,
    ) -> Result<Self, StoreError> {
        Self::with_admission(store, ledger, reader, now, shared_admission())
    }

    /// [Self::new] with its own provider read gate (tests that hold the gate).
    pub fn with_admission(
        store: Arc<dyn SecretStore>,
        ledger: Arc<dyn SecretRequestLedger>,
        reader: Option<Arc<dyn ReferenceReader>>,
        now: Clock,
        admission: Arc<ReadAdmission>,
    ) -> Result<Self, StoreError> {
        let salt = store.get_or_create_random(SALT_NAME, 32)?;
        let salt = salt.iter().map(|b| format!("{b:02x}")).collect::<String>();
        // Beside the store's own files so the same owner-only directory rules apply (v1 :150-151).
        let store_dir = store.directory().map(Path::to_path_buf);
        let consume_lock = store.consume_lock();
        let files_dir = store_dir.as_ref().map(|dir| dir.join("files"));
        let service = Self {
            store,
            ledger,
            reader,
            admission,
            salt,
            files_dir,
            consume_lock,
            now,
        };
        service.sweep();
        Ok(service)
    }

    #[cfg(test)]
    pub fn admission_gate(&self) -> &Arc<ReadAdmission> {
        &self.admission
    }

    fn lock(&self) -> MutexGuard<'_, ()> {
        self.consume_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// v1 `refFor` (:44-50): HMAC-SHA256 of thread and request id under the salt, 32 hex.
    pub fn ref_for(&self, thread_id: &ThreadId, request_id: &RequestId) -> SecretRef {
        let mut mac =
            <Hmac<sha2::Sha256> as hmac::digest::KeyInit>::new_from_slice(self.salt.as_bytes())
                .expect("HMAC takes any key");
        mac.update(thread_id.as_str().as_bytes());
        mac.update(b"\0");
        mac.update(request_id.as_str().as_bytes());
        let digest = mac.finalize().into_bytes();
        let hex: String = digest[..16].iter().map(|b| format!("{b:02x}")).collect();
        SecretRef(format!("{SECRET_REF_PREFIX}{hex}"))
    }

    fn name_of(&self, thread_id: &ThreadId, request_id: &RequestId) -> String {
        self.ref_for(thread_id, request_id)
            .store_name()
            .expect("a minted ref matches the pattern")
    }

    /// v1 `removeLogged` (:335-343).
    fn remove_logged(&self, name: &str) -> bool {
        match self.store.remove(name) {
            Ok(()) => true,
            Err(error) => {
                tracing::warn!(
                    error_tag = error.kind(),
                    "Could not delete a secret request value"
                );
                false
            }
        }
    }

    /// One use: removes the stored copy and succeeds only for the caller whose removal took it.
    /// Gone already (another caller used it) reads as unavailable; a failed removal hands nothing out.
    fn remove_used(&self, name: &str) -> Result<(), SecretRequestError> {
        match self.store.remove_present(name) {
            Ok(true) => Ok(()),
            Ok(false) => Err(Reason::RefUnavailable.into()),
            Err(error) => {
                tracing::warn!(
                    error_tag = error.kind(),
                    "Could not delete a secret request value"
                );
                Err(Reason::ConsumeFailed.into())
            }
        }
    }

    /// v1 `answer` (:157-325): a person's answer to a pending request.
    pub async fn answer(&self, input: SecretRequestAnswerInput) -> Result<(), SecretRequestError> {
        let span = tracing::info_span!(
            "SecretRequests.answer",
            thread_id = %input.thread_id,
            answer = answer_type(&input.answer)
        );
        self.answer_inner(input).instrument(span).await
    }

    async fn answer_inner(
        &self,
        input: SecretRequestAnswerInput,
    ) -> Result<(), SecretRequestError> {
        let SecretRequestAnswerInput {
            thread_id,
            request_id,
            answer,
        } = input;
        let entry = self
            .ledger
            .load(&thread_id, &request_id)
            .await
            .map_err(|_| Reason::LoadFailed)?
            .ok_or(Reason::NotFound)?;
        let item = entry.request;
        if item.status != SecretRequestStatus::Pending {
            return Err(Reason::AlreadyAnswered.into());
        }
        let matches = match (&item.kind, &answer) {
            (_, SecretRequestAnswer::Decline) => true,
            (SecretRequestKind::Login, a) => matches!(a, SecretRequestAnswer::SaveLogin { .. }),
            (SecretRequestKind::Card, a) => matches!(a, SecretRequestAnswer::SaveCard { .. }),
            (SecretRequestKind::Code | SecretRequestKind::Secret, a) => matches!(
                a,
                SecretRequestAnswer::Save { .. } | SecretRequestAnswer::Reference { .. }
            ),
            // A kind from a newer build: nothing but a decline is understood.
            (SecretRequestKind::Unknown(_), _) => false,
        };
        if !matches {
            return Err(Reason::AnswerMismatch.into());
        }
        let card = match &answer {
            SecretRequestAnswer::SaveCard {
                number,
                expiry_month,
                expiry_year,
                cvc,
                name,
            } => Some(normalize_card_details(CardDetails {
                number: number.clone(),
                expiry_month: expiry_month.clone(),
                expiry_year: expiry_year.clone(),
                cvc: cvc.clone(),
                name: name.clone(),
            })),
            _ => None,
        };
        let code_setup = match &answer {
            SecretRequestAnswer::SaveLogin {
                authenticator_setup_key: Some(key),
                ..
            } => Some(parse_setup_key(key).ok_or(Reason::InvalidAuthenticatorSetupKey)?),
            _ => None,
        };
        if code_setup.is_some() && item.site_origin.is_none() {
            return Err(Reason::OriginRequired.into());
        }
        let card = match card {
            Some(None) => return Err(Reason::InvalidCard.into()),
            Some(Some(card)) => Some(card),
            None => None,
        };
        if card.is_some() && item.site_origin.is_none() {
            return Err(Reason::OriginRequired.into());
        }
        match &answer {
            SecretRequestAnswer::SaveLogin { password, .. }
                if utf16_len(password) < SIGN_IN_SECRET_MIN_LENGTH =>
            {
                return Err(Reason::TooShortForSignIn.into());
            }
            SecretRequestAnswer::Save { secret }
                if item.site_origin.is_some() && utf16_len(secret) < SIGN_IN_SECRET_MIN_LENGTH =>
            {
                return Err(Reason::TooShortForSignIn.into());
            }
            _ => {}
        }
        if !entry.asker_active {
            return Err(Reason::AgentStopped.into());
        }
        let reference_value = match &answer {
            SecretRequestAnswer::Reference { reference } => {
                let reader = self.reader.as_deref().ok_or(Reason::ReferenceUnreadable)?;
                let value = self
                    .admission
                    .read(reader, reference)
                    .await
                    .map_err(|()| Reason::ReferenceUnreadable)?;
                if value.expose().trim_matches(is_js_space).is_empty() {
                    return Err(Reason::ReferenceUnreadable.into());
                }
                if item.site_origin.is_some()
                    && utf16_len(value.expose()) < SIGN_IN_SECRET_MIN_LENGTH
                {
                    return Err(Reason::TooShortForSignIn.into());
                }
                Some(value)
            }
            _ => None,
        };
        let name = self.name_of(&thread_id, &item.request_id);
        // One answer per request at a time from here to the recording and its cleanup (final
        // review 5), with the status checked again under the lock: a second answer then sees the
        // first one's status, so it can neither recreate a value already handed out nor delete a
        // value another answer recorded. Provider reads above stay concurrent (v1 admission).
        let slot = AnswerSlot::take(name.clone());
        let _answering = slot.lock.lock().await;
        let current = self
            .ledger
            .load(&thread_id, &item.request_id)
            .await
            .map_err(|_| Reason::LoadFailed)?
            .ok_or(Reason::NotFound)?;
        if current.request.status != SecretRequestStatus::Pending {
            return Err(Reason::AlreadyAnswered.into());
        }
        if !current.asker_active {
            return Err(Reason::AgentStopped.into());
        }
        let declined = matches!(answer, SecretRequestAnswer::Decline);
        // Until this answer is recorded and confirmed, a stored value is removed on every way out,
        // including this future being dropped mid-await (final review 6): nothing is left behind
        // for a later decline or retry to find.
        let mut unconfirmed = UnconfirmedValue {
            service: self,
            name: &name,
            armed: false,
        };
        if declined {
            // An earlier answer cancelled or crashed between storing and recording may have left a
            // value; a decline removes it, and is not recorded while it cannot (final review 7), so
            // the request stays open for another answer.
            let _guard = self.lock();
            // Only a leftover no answer confirmed goes; a confirmed value belongs to a recorded
            // answer (round 8 P2).
            let confirmed = matches!(
                self.store.get(&name),
                Ok(Some(bytes)) if serde_json::from_slice::<StoredSecret>(&bytes)
                    .is_ok_and(|stored| stored.unconfirmed.is_none())
            );
            if confirmed {
                return Err(Reason::AlreadyAnswered.into());
            }
            if !self.remove_logged(&name) {
                return Err(Reason::StoreFailed.into());
            }
        }
        let mut encoded_written = Vec::new();
        // Created before recording, so the request never shows saved before storage. Under the
        // answer lock with the request still pending, a value already there is one an earlier
        // answer left without a record (a crash, or a removal that failed): this answer's value
        // replaces it (final review 6; v1 kept the old one, :244-245).
        if !declined {
            let value = match answer {
                SecretRequestAnswer::Reference { .. } => reference_value
                    .ok_or(Reason::ReferenceUnreadable)?
                    .into_inner(),
                SecretRequestAnswer::Save { secret } => secret,
                SecretRequestAnswer::SaveLogin {
                    username, password, ..
                } => serde_json::to_string(&LoginItem { username, password })
                    .expect("a login item serializes"),
                SecretRequestAnswer::SaveCard { .. } => {
                    let card = card.ok_or(Reason::InvalidCard)?;
                    serde_json::to_string(&CardItem {
                        number: card.number,
                        expiry_month: card.expiry_month,
                        expiry_year: card.expiry_year,
                        cvc: card.cvc,
                        name: card.name,
                    })
                    .expect("a card item serializes")
                }
                SecretRequestAnswer::Decline => unreachable!("declined above"),
            };
            let is_login = matches!(item.kind, SecretRequestKind::Login);
            let is_card = matches!(item.kind, SecretRequestKind::Card);
            let scope = self
                .ledger
                .scope(&thread_id)
                .await
                .map_err(|_| Reason::LoadFailed)?;
            let stored = StoredSecret {
                scope,
                value,
                saved_at: (self.now)(),
                origin: item.site_origin.clone(),
                login_thread_id: is_login.then(|| thread_id.as_str().to_owned()),
                card_thread_id: is_card.then(|| thread_id.as_str().to_owned()),
                login_in_flight: None,
                login_consumed: None,
                code_setup,
                code_fills: None,
                code_expires_at: None,
                unconfirmed: Some(true),
            };
            let encoded = serde_json::to_vec(&stored).expect("a stored secret serializes");
            unconfirmed.armed = true;
            encoded_written.clone_from(&encoded);
            let stored = match self.store.create(&name, &encoded) {
                Err(error) if error.is_already_exists() => {
                    let _guard = self.lock();
                    // Only a leftover no answer confirmed is replaced; a confirmed value belongs
                    // to a recorded answer and is never overwritten.
                    let leftover = match self.store.get(&name) {
                        Ok(Some(bytes)) => serde_json::from_slice::<StoredSecret>(&bytes)
                            .map_or(true, |existing| existing.unconfirmed == Some(true)),
                        Ok(None) => true,
                        Err(_) => false,
                    };
                    if !leftover {
                        unconfirmed.armed = false;
                        return Err(Reason::AlreadyAnswered.into());
                    }
                    self.store.set(&name, &encoded)
                }
                other => other,
            };
            if let Err(error) = stored {
                tracing::warn!(error_tag = error.kind(), "Could not store a secret answer");
                return Err(Reason::StoreFailed.into());
            }
        }
        let status = if declined {
            SecretRequestStatus::Declined
        } else {
            SecretRequestStatus::Saved
        };
        let record = SecretRequest {
            status: status.clone(),
            ..item.clone()
        };
        if self.ledger.record(&thread_id, &record).await.is_err() {
            // Failed saves are cleared (the guard) so the pending card can be answered again
            // (:302-307).
            return Err(Reason::RecordFailed.into());
        }
        if declined {
            return Ok(());
        }
        // The wait may have closed the card, or the asker stopped while this answer was being
        // recorded; delete unrecorded answers because no one receives their refs (:310-323). A
        // request that is gone counts as not recorded (final review 6).
        let recorded = self
            .ledger
            .load(&thread_id, &item.request_id)
            .await
            .map_err(|_| Reason::RecordFailed)?
            .ok_or(Reason::RecordFailed)?;
        if recorded.request.status != SecretRequestStatus::Saved || !recorded.asker_active {
            return Err(Reason::AgentStopped.into());
        }
        // Confirmed: the value becomes usable. Under the lock, and only if it is still the
        // envelope this answer wrote.
        let _guard = self.lock();
        match self.store.get(&name) {
            Ok(Some(bytes)) if bytes == encoded_written => {
                let mut confirmed: StoredSecret =
                    serde_json::from_slice(&bytes).expect("this answer's envelope decodes");
                confirmed.unconfirmed = None;
                self.write_ref(&name, &confirmed)?;
            }
            _ => return Err(Reason::StoreFailed.into()),
        }
        unconfirmed.armed = false;
        Ok(())
    }

    /// v1 `savedRef` (:327-333): the ref minted when this request was saved, for the tool that
    /// asked.
    pub fn saved_ref(&self, thread_id: &ThreadId, request_id: &RequestId) -> Option<SecretRef> {
        let secret_ref = self.ref_for(thread_id, request_id);
        let name = secret_ref.store_name()?;
        // An answer still being recorded has no ref yet (final review 7).
        let usable = matches!(
            self.store.get(&name),
            Ok(Some(bytes)) if serde_json::from_slice::<StoredSecret>(&bytes)
                .is_ok_and(|stored| stored.unconfirmed.is_none())
        );
        usable.then_some(secret_ref)
    }

    /// v1 `consume` (:347-355): a plain ref's value, once, in its scope.
    pub fn consume(
        &self,
        secret_ref: &SecretRef,
        scope: &str,
    ) -> Result<SecretValue, SecretRequestError> {
        let _span = tracing::info_span!("SecretRequests.consume").entered();
        let _guard = self.lock();
        self.consume_ref(secret_ref, scope, None)
    }

    /// v1 `consumeForOrigin` (:415-432): a sign-in ref's value, used only when the destination's
    /// origin is the one the card showed.
    pub async fn consume_for_origin(
        &self,
        secret_ref: &SecretRef,
        thread_id: &ThreadId,
        origin: &str,
    ) -> Result<SecretValue, SecretRequestError> {
        let scope = self
            .ledger
            .scope(thread_id)
            .await
            .map_err(|_| Reason::LoadFailed)?;
        let _span = tracing::info_span!("SecretRequests.consumeForOrigin").entered();
        let _guard = self.lock();
        self.consume_ref(secret_ref, &scope, Some(origin))
    }

    /// A plain ref's value for a device fill (a phone's secure field), once, in the thread's scope.
    /// Website-bound, login and card refs are refused: they belong to a site's sign-in, never to an
    /// app on a device. `validate` runs under the lock before removal; if it fails, the ref stays.
    pub async fn consume_for_device_if<T, E>(
        &self,
        secret_ref: &SecretRef,
        thread_id: &ThreadId,
        validate: impl FnOnce(&str) -> Result<T, E>,
    ) -> Result<T, UseError<E>> {
        let scope = self
            .ledger
            .scope(thread_id)
            .await
            .map_err(|_| SecretRequestError::new(Reason::LoadFailed))?;
        let _span = tracing::info_span!("SecretRequests.consumeForDeviceIf").entered();
        let _guard = self.lock();
        let stored = self.read_ref(secret_ref, &scope, false)?;
        if stored.card_thread_id.is_some() {
            return Err(SecretRequestError::new(Reason::CardRef).into());
        }
        if stored.login_thread_id.is_some() {
            return Err(SecretRequestError::new(Reason::LoginRef).into());
        }
        if stored.origin.is_some() {
            return Err(SecretRequestError::new(Reason::OriginBound).into());
        }
        let validated = validate(&stored.value).map_err(UseError::Fill)?;
        let name = secret_ref
            .store_name()
            .ok_or_else(|| SecretRequestError::new(Reason::InvalidRef))?;
        self.remove_used(&name)?;
        Ok(validated)
    }

    /// v1 `readRef` (:357-385): a live ref's envelope, left in the store. Call under the lock.
    fn read_ref(
        &self,
        secret_ref: &SecretRef,
        scope: &str,
        for_code: bool,
    ) -> Result<StoredSecret, SecretRequestError> {
        let name = secret_ref.store_name().ok_or(Reason::InvalidRef)?;
        let bytes = self.store.get(&name).map_err(|_| Reason::ReadFailed)?;
        let stored = bytes
            .and_then(|bytes| serde_json::from_slice::<StoredSecret>(&bytes).ok())
            .filter(|stored| stored.scope == scope && stored.unconfirmed.is_none())
            .ok_or(Reason::RefUnavailable)?;
        if !for_code && stored.login_consumed == Some(true) {
            return Err(Reason::RefUnavailable.into());
        }
        // A ref a fill holds right now is not handed out again: the fill either spends it or,
        // when nothing was delivered, puts it back.
        if !for_code && stored.login_in_flight == Some(true) {
            return Err(Reason::RefUnavailable.into());
        }
        if !for_code && (self.now)() - stored.saved_at > SECRET_REF_TTL_MS {
            self.remove_logged(&name);
            return Err(Reason::RefExpired.into());
        }
        Ok(stored)
    }

    /// v1 `consumeRef` (:387-413). Call under the lock.
    fn consume_ref(
        &self,
        secret_ref: &SecretRef,
        scope: &str,
        origin: Option<&str>,
    ) -> Result<SecretValue, SecretRequestError> {
        let stored = self.read_ref(secret_ref, scope, false)?;
        if stored.card_thread_id.is_some() {
            return Err(Reason::CardRef.into());
        }
        if stored.login_thread_id.is_some() {
            return Err(Reason::LoginRef.into());
        }
        // Checked before removal, so a wrong destination leaves the ref usable on its own site.
        match (origin, stored.origin.as_deref()) {
            (None, Some(_)) => return Err(Reason::OriginBound.into()),
            (Some(_), None) => return Err(Reason::OriginRequired.into()),
            (Some(wanted), Some(saved)) if wanted != saved => {
                return Err(Reason::OriginMismatch.into());
            }
            _ => {}
        }
        // One use: if the stored copy cannot be deleted, the value is not handed out.
        let name = secret_ref.store_name().ok_or(Reason::InvalidRef)?;
        self.remove_used(&name)?;
        Ok(SecretValue(stored.value))
    }

    fn write_ref(&self, name: &str, stored: &StoredSecret) -> Result<(), SecretRequestError> {
        let encoded = serde_json::to_vec(stored).expect("a stored secret serializes");
        self.store.set(name, &encoded).map_err(|error| {
            tracing::warn!(error_tag = error.kind(), "Could not update a secret ref");
            Reason::StoreFailed.into()
        })
    }

    /// v1 `useLogin` (:530-533): hands the login item to `fill`, and spends it by what the fill
    /// delivered.
    pub async fn use_login<F, Fut, E>(
        &self,
        target: FillTarget<'_>,
        fill: F,
    ) -> Result<LoginDelivery, UseError<E>>
    where
        F: FnOnce(LoginItem) -> Fut,
        Fut: Future<Output = Result<LoginDelivery, E>>,
    {
        self.use_reserved(
            target,
            Reserved::Login,
            |stored| serde_json::from_str::<LoginItem>(&stored.value).ok(),
            fill,
        )
        .await
    }

    /// A plain sign-in ref's value for a fill on its own origin, reserved like a login item: a
    /// fill that delivered nothing (refused before typing) puts the ref back so it still works on
    /// its site; any other outcome, or a failed or dropped fill, spends it. GOAT 1's
    /// `consumeForOrigin` (:415-432) spent the ref before the fill, so a refusal lost it.
    pub async fn use_secret<F, Fut, E>(
        &self,
        target: FillTarget<'_>,
        fill: F,
    ) -> Result<LoginDelivery, UseError<E>>
    where
        F: FnOnce(SecretValue) -> Fut,
        Fut: Future<Output = Result<LoginDelivery, E>>,
    {
        self.use_reserved(
            target,
            Reserved::Secret,
            |stored| Some(SecretValue(stored.value.clone())),
            fill,
        )
        .await
    }

    /// A plain ref's value for a device fill (a phone's secure field), reserved like
    /// [Self::use_secret]: website-bound, login and card refs are refused and kept; a fill that
    /// delivered nothing (refused before typing) puts the ref back; any other outcome, or a failed
    /// or dropped fill, spends it.
    pub async fn use_device_secret<F, Fut, E>(
        &self,
        secret_ref: &SecretRef,
        thread_id: &ThreadId,
        fill: F,
    ) -> Result<LoginDelivery, UseError<E>>
    where
        F: FnOnce(SecretValue) -> Fut,
        Fut: Future<Output = Result<LoginDelivery, E>>,
    {
        self.use_reserved(
            FillTarget {
                secret_ref,
                thread_id,
                origin: "",
            },
            Reserved::Device,
            |stored| Some(SecretValue(stored.value.clone())),
            fill,
        )
        .await
    }

    /// v1 `useCard` (:534-537).
    pub async fn use_card<F, Fut, E>(
        &self,
        target: FillTarget<'_>,
        fill: F,
    ) -> Result<LoginDelivery, UseError<E>>
    where
        F: FnOnce(CardDetails) -> Fut,
        Fut: Future<Output = Result<LoginDelivery, E>>,
    {
        self.use_reserved(
            target,
            Reserved::Card,
            |stored| {
                serde_json::from_str::<CardItem>(&stored.value)
                    .ok()
                    .map(|card| CardDetails {
                        number: card.number,
                        expiry_month: card.expiry_month,
                        expiry_year: card.expiry_year,
                        cvc: card.cvc,
                        name: card.name,
                    })
            },
            fill,
        )
        .await
    }

    /// v1 `useOneTimeCode` (:538-541): hands the authenticator setup to `fill`, which fills a code
    /// it generates ([super::authenticator::generate_code]); the seed never leaves the host.
    pub async fn use_one_time_code<F, Fut, E>(
        &self,
        target: FillTarget<'_>,
        fill: F,
    ) -> Result<LoginDelivery, UseError<E>>
    where
        F: FnOnce(AuthenticatorSetup) -> Fut,
        Fut: Future<Output = Result<LoginDelivery, E>>,
    {
        self.use_reserved(
            target,
            Reserved::Code,
            |stored| stored.code_setup.clone(),
            fill,
        )
        .await
    }

    /// v1 `useReserved` (:443-528). The ref is marked in flight while `fill` runs; a fill that
    /// fails, or is dropped part way (v1 interruption, :484-491), removes it.
    async fn use_reserved<A, F, Fut, E>(
        &self,
        target: FillTarget<'_>,
        kind: Reserved,
        decode: impl FnOnce(&StoredSecret) -> Option<A>,
        fill: F,
    ) -> Result<LoginDelivery, UseError<E>>
    where
        F: FnOnce(A) -> Fut,
        Fut: Future<Output = Result<LoginDelivery, E>>,
    {
        let scope = self
            .ledger
            .scope(target.thread_id)
            .await
            .map_err(|_| SecretRequestError::new(Reason::LoadFailed))?;
        let name = target
            .secret_ref
            .store_name()
            .ok_or(SecretRequestError::new(Reason::InvalidRef))?;
        let (stored, item) = {
            let _guard = self.lock();
            let stored = self.read_ref(target.secret_ref, &scope, kind == Reserved::Code)?;
            if matches!(kind, Reserved::Secret | Reserved::Device) {
                // Same order as [Self::consume_ref] and [Self::consume_for_device_if]; the scope
                // was checked by read_ref.
                if stored.card_thread_id.is_some() {
                    return Err(SecretRequestError::new(Reason::CardRef).into());
                }
                if stored.login_thread_id.is_some() {
                    return Err(SecretRequestError::new(Reason::LoginRef).into());
                }
                if kind == Reserved::Secret && stored.origin.is_none() {
                    return Err(SecretRequestError::new(Reason::OriginRequired).into());
                }
                if kind == Reserved::Device && stored.origin.is_some() {
                    return Err(SecretRequestError::new(Reason::OriginBound).into());
                }
            }
            let owner = match kind {
                Reserved::Card => stored.card_thread_id.as_deref(),
                Reserved::Login | Reserved::Code => stored.login_thread_id.as_deref(),
                // Plain refs are bound to their scope (read_ref), not to one thread (v1 :371).
                Reserved::Secret | Reserved::Device => Some(target.thread_id.as_str()),
            };
            if owner != Some(target.thread_id.as_str())
                || stored.login_in_flight == Some(true)
                || (kind == Reserved::Login && stored.login_consumed == Some(true))
                || (kind == Reserved::Code && stored.code_setup.is_none())
            {
                return Err(SecretRequestError::new(Reason::RefUnavailable).into());
            }
            // A device ref has no origin (checked above); every other kind fills only its own.
            if kind != Reserved::Device && stored.origin.as_deref() != Some(target.origin) {
                return Err(SecretRequestError::new(Reason::OriginMismatch).into());
            }
            if kind == Reserved::Code
                && (self.now)()
                    >= stored
                        .code_expires_at
                        .unwrap_or(stored.saved_at + SECRET_REF_TTL_MS)
            {
                if stored.login_consumed == Some(true) {
                    self.remove_logged(&name);
                }
                return Err(SecretRequestError::new(Reason::RefExpired).into());
            }
            let item = decode(&stored).ok_or(SecretRequestError::new(Reason::ReadFailed))?;
            let mut in_flight = stored.clone();
            in_flight.login_in_flight = Some(true);
            // A reservation that may or may not have been written is not left behind: the item
            // is removed (fail closed; the person is asked again) rather than stuck in flight.
            if let Err(error) = self.write_ref(&name, &in_flight) {
                self.remove_logged(&name);
                return Err(error.into());
            }
            // Live from the moment it is written, under the same lock, so a sweep (which also
            // holds it) never sees this reservation as abandoned (fix-forward review P2).
            live_reservations()
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .insert(name.clone());
            (stored, item)
        };
        let mut reservation = Reservation {
            requests: self,
            name: &name,
            armed: true,
        };
        let delivery = match fill(item).await {
            Ok(delivery) => delivery,
            Err(error) => {
                reservation.release_removing();
                return Err(UseError::Fill(error));
            }
        };
        let _guard = self.lock();
        // The reservation must still be there: a sweep may have expired it while the fill ran, and
        // writing the envelope read before the fill back would restore a used value (final
        // review 3). Gone or no longer in flight: nothing is written.
        // Confirmed gone or no longer in flight: nothing to write. A read or decode failure is not
        // proof it is gone, so the item is removed (it held a value the fill used) and the caller
        // hears of it (final review 4).
        match self.store.get(&name) {
            Ok(None) => {
                reservation.armed = false;
                return Ok(delivery);
            }
            Ok(Some(bytes)) => match serde_json::from_slice::<StoredSecret>(&bytes) {
                Ok(current) if current.login_in_flight == Some(true) => {}
                Ok(_) => {
                    reservation.armed = false;
                    return Ok(delivery);
                }
                Err(_) => {
                    self.remove_logged(&name);
                    reservation.armed = false;
                    return Err(SecretRequestError::new(Reason::ReadFailed).into());
                }
            },
            Err(error) => {
                tracing::warn!(
                    error_tag = error.kind(),
                    "Could not read a secret ref after its fill"
                );
                self.remove_logged(&name);
                reservation.armed = false;
                return Err(SecretRequestError::new(Reason::ReadFailed).into());
            }
        }
        let settled = self.settle_fill(&name, kind, &stored, delivery);
        // The fill used the value; a failed update must not leave it on disk in flight, so the
        // ref is removed then (still under the lock, so the guard below has nothing to do).
        if settled.is_err() {
            self.remove_logged(&name);
        }
        reservation.armed = false;
        settled.map_err(UseError::Secret)
    }

    /// The store update after a fill (v1 :492-526). Call under the lock.
    fn settle_fill(
        &self,
        name: &str,
        kind: Reserved,
        stored: &StoredSecret,
        delivery: LoginDelivery,
    ) -> Result<LoginDelivery, SecretRequestError> {
        if delivery == LoginDelivery::None {
            self.write_ref(name, stored)?;
            return Ok(delivery);
        }
        if kind == Reserved::Login && stored.code_setup.is_some() {
            let mut spent = stored.clone();
            spent.value = String::new();
            spent.login_consumed = Some(true);
            spent.code_expires_at = Some((self.now)() + CODE_AFTER_LOGIN_MS);
            self.write_ref(name, &spent)?;
            return Ok(delivery);
        }
        if kind == Reserved::Code
            && delivery == LoginDelivery::Complete
            && stored.code_fills.unwrap_or(0) < CODE_EXTRA_FILLS
        {
            let mut counted = stored.clone();
            counted.code_fills = Some(stored.code_fills.unwrap_or(0) + 1);
            self.write_ref(name, &counted)?;
            return Ok(delivery);
        }
        if kind == Reserved::Code && stored.login_consumed != Some(true) {
            let mut login = stored.clone();
            login.code_setup = None;
            login.code_fills = None;
            login.code_expires_at = None;
            self.write_ref(name, &login)?;
            return Ok(delivery);
        }
        self.remove_used(name)?;
        Ok(delivery)
    }

    /// v1 `saveToFile` (:543-596): moves a saved `file` request's value to an owner-only file and
    /// returns its path. Only a card that told the person the agent's commands can read the value
    /// may write it out.
    pub async fn save_to_file(
        &self,
        thread_id: &ThreadId,
        request_id: &RequestId,
    ) -> Result<PathBuf, SecretRequestError> {
        let entry = self
            .ledger
            .load(thread_id, request_id)
            .await
            .map_err(|_| Reason::LoadFailed)?;
        let item = match entry {
            Some(entry)
                if entry.request.status == SecretRequestStatus::Saved
                    && entry.request.delivery == Some(SecretDelivery::File) =>
            {
                entry.request
            }
            _ => return Err(Reason::NotAFileRequest.into()),
        };
        let files_dir = self.files_dir.as_deref().ok_or(Reason::StoreFailed)?;
        let scope = self
            .ledger
            .scope(thread_id)
            .await
            .map_err(|_| Reason::LoadFailed)?;
        let secret_ref = self.ref_for(thread_id, &item.request_id);
        let hex = secret_ref.hex().expect("a minted ref matches the pattern");
        let name = format!("secret-request-{hex}");
        let file = files_dir.join(hex);
        let _guard = self.lock();
        // One use: the file counts as delivered only once the stored copy is gone. A retry gets
        // the file the first call wrote and finishes that removal.
        let remove_stored = |file: PathBuf| {
            if self.remove_logged(&name) {
                Ok(file)
            } else {
                Err(SecretRequestError::new(Reason::ConsumeFailed))
            }
        };
        // Only a regular file the first call wrote counts (never a link or a directory there).
        if std::fs::symlink_metadata(&file).is_ok_and(|m| m.is_file()) {
            // A fill holding this ref decides it; the file is not handed out alongside it. A row
            // that cannot be read or decoded counts as held (fail closed).
            let held = match self.store.get(&name) {
                Ok(None) => false,
                Ok(Some(bytes)) => serde_json::from_slice::<StoredSecret>(&bytes)
                    .map_or(true, |stored| stored.login_in_flight == Some(true)),
                Err(_) => true,
            };
            if held {
                return Err(Reason::RefUnavailable.into());
            }
            return remove_stored(file);
        }
        // The stored value goes only after the file is complete, so a failed write can retry.
        let stored = self.read_ref(&secret_ref, &scope, false)?;
        if stored.origin.is_some() {
            return Err(Reason::OriginBound.into());
        }
        write_value_file(files_dir, &file, stored.value.as_bytes()).map_err(|_| {
            tracing::warn!("Could not write a secret file");
            Reason::StoreFailed
        })?;
        remove_stored(file)
    }

    /// v1 `sweepExpired` + `sweepExpiredFiles` (:598-642): removes expired values and files.
    /// Returns how many of each it removed.
    pub fn sweep(&self) -> (usize, usize) {
        let now = (self.now)();
        let mut removed = 0;
        match self.store.names() {
            Ok(names) => {
                for name in names {
                    let Some(hex) = name.strip_prefix("secret-request-") else {
                        continue;
                    };
                    if hex.len() != 32
                        || !hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
                    {
                        continue;
                    }
                    let _guard = self.lock();
                    // A read that fails is not proof the value expired: it stays for the next
                    // sweep (stage 1 P2s, final review 6).
                    let stored = match self.store.get(&name) {
                        Ok(bytes) => bytes
                            .and_then(|bytes| serde_json::from_slice::<StoredSecret>(&bytes).ok()),
                        Err(error) => {
                            tracing::warn!(
                                error_tag = error.kind(),
                                "Could not read a secret ref while sweeping"
                            );
                            continue;
                        }
                    };
                    // A reservation no fill in this process holds was left by one that ended
                    // mid-fill: the value may have been used, so it goes (fail closed).
                    let abandoned = stored
                        .as_ref()
                        .is_some_and(|stored| stored.login_in_flight == Some(true))
                        && !live_reservations()
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner())
                            .contains(&name);
                    let live = !abandoned
                        && stored.is_some_and(|stored| {
                            match (stored.login_consumed, stored.code_expires_at) {
                                (Some(true), Some(expires_at)) => now < expires_at,
                                _ => now - stored.saved_at <= SECRET_REF_TTL_MS,
                            }
                        });
                    if !live && self.remove_logged(&name) {
                        removed += 1;
                    }
                }
            }
            Err(error) => tracing::warn!(
                error_tag = error.kind(),
                "Could not sweep expired secret refs"
            ),
        }
        // Temporary copies a crashed or failed write left behind (final review 2).
        removed += self.store.remove_stale_temporaries(now);
        let files_removed = self
            .files_dir
            .as_deref()
            .map_or(0, |dir| sweep_files(dir, now));
        (removed, files_removed)
    }
}

/// Reads a password-manager reference through the one process-wide read gate (v1
/// `withSecretReadAdmission`, `secretResolver.ts:16-48`): eight reads at a time, up to 128 waiting,
/// more are refused; a caller dropped while it waits frees its place. Every vault read in the host
/// goes through here (secure-input answers and other lanes' credential references alike).
pub async fn read_reference(
    reader: &dyn ReferenceReader,
    reference: &SecretReference,
) -> Result<SecretValue, ()> {
    shared_admission().read(reader, reference).await
}

/// The provider read gate every service in this process shares (v1 `secretResolver.ts:11-14`:
/// module-level `activeReads` / `waitingReads`).
pub fn shared_admission() -> Arc<ReadAdmission> {
    static SHARED: std::sync::OnceLock<Arc<ReadAdmission>> = std::sync::OnceLock::new();
    SHARED
        .get_or_init(|| Arc::new(ReadAdmission::new()))
        .clone()
}

/// Removes the reservation of a fill that did not finish (failed or dropped).
struct Reservation<'a> {
    requests: &'a SecretRequests,
    name: &'a str,
    armed: bool,
}

impl Reservation<'_> {
    fn release_removing(&mut self) {
        if std::mem::take(&mut self.armed) {
            let _guard = self.requests.lock();
            self.requests.remove_logged(self.name);
        }
    }
}

impl Drop for Reservation<'_> {
    fn drop(&mut self) {
        self.release_removing();
        live_reservations()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(self.name);
    }
}

/// The names of reservations a fill in this process holds right now (one GOAT server per data
/// dir, docs/DECISIONS.md). An in-flight envelope not in it was left by a process that ended
/// mid-fill; the sweep removes it (stage 1 P2s, final review 6).
fn live_reservations() -> &'static Mutex<HashSet<String>> {
    static LIVE: std::sync::OnceLock<Mutex<HashSet<String>>> = std::sync::OnceLock::new();
    LIVE.get_or_init(Default::default)
}

fn answer_type(answer: &SecretRequestAnswer) -> &'static str {
    match answer {
        SecretRequestAnswer::Save { .. } => "save",
        SecretRequestAnswer::SaveLogin { .. } => "save_login",
        SecretRequestAnswer::SaveCard { .. } => "save_card",
        SecretRequestAnswer::Decline => "decline",
        SecretRequestAnswer::Reference { .. } => "reference",
    }
}

/// v1 :580-593: the files directory owner-only (0700; the owner-only DACL on Windows), a fresh `.partial` opened exclusively owner-only, then
/// renamed into place.
fn write_value_file(dir: &Path, file: &Path, value: &[u8]) -> std::io::Result<()> {
    goat2_engine_api::private_fs::create_private_dir_all(dir)?;
    let mut partial = file.as_os_str().to_owned();
    partial.push(".partial");
    let partial = PathBuf::from(partial);
    match std::fs::remove_file(&partial) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    // A write, mode or rename failure removes the partial copy at once: nothing of the value
    // stays outside the store (v1 left it to the retry or the sweep).
    let written =
        write_exclusive(&partial, value, false).and_then(|()| std::fs::rename(&partial, file));
    if written.is_err() {
        let _ = std::fs::remove_file(&partial);
    }
    written
}

/// v1 `sweepExpiredFiles` (:625-641): files (and partials) older than the TTL by mtime.
fn sweep_files(dir: &Path, now: i64) -> usize {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    let mut removed = 0;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let partial = name.ends_with(".partial");
        let hex = name.strip_suffix(".partial").unwrap_or(name);
        if hex.len() != 32 || !hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
            continue;
        }
        // A partial copy is left only by a write that ended badly: gone after a minute, not a day.
        let keep_for = if partial {
            super::store::STALE_TEMPORARY_MS
        } else {
            SECRET_REF_TTL_MS
        };
        let modified = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as i64);
        if modified.is_some_and(|mtime| now - mtime <= keep_for) {
            continue;
        }
        if std::fs::remove_file(entry.path()).is_ok() {
            removed += 1;
        }
    }
    removed
}

#[cfg(test)]
mod admission_tests {
    use super::*;

    struct Forever;

    #[async_trait]
    impl ReferenceReader for Forever {
        async fn read(&self, _reference: &SecretReference) -> Result<SecretValue, ()> {
            std::future::pending().await
        }
    }

    fn reference() -> SecretReference {
        serde_json::from_value(serde_json::json!({"provider": "vault", "reference": "op://v/i/f"}))
            .unwrap()
    }

    // Review r1: an answer cancelled while it waits for a read slot frees its waiting place.
    #[tokio::test]
    async fn cancelled_waiters_free_their_places() {
        let admission = Arc::new(ReadAdmission::new());
        let reference = reference();
        let mut busy = Vec::new();
        for _ in 0..MAX_ACTIVE_READS {
            let (admission, reference) = (admission.clone(), reference.clone());
            busy.push(tokio::spawn(async move {
                let _ = admission.read(&Forever, &reference).await;
            }));
        }
        while admission.active.available_permits() > 0 {
            tokio::task::yield_now().await;
        }
        for _ in 0..(MAX_WAITING_READS + 10) {
            let waited = tokio::time::timeout(
                std::time::Duration::from_millis(1),
                admission.read(&Forever, &reference),
            )
            .await;
            assert!(waited.is_err(), "queued until cancelled, never refused");
        }
        assert_eq!(admission.waiting.load(Ordering::SeqCst), 0);
        for task in busy {
            task.abort();
        }
    }
}
