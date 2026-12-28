//! Secure-input answers behind one-use refs (stage 1).
//!
//! Port of GOAT v1 `apps/server/src/secrets/SecretRequests.ts` @ 916b5ccc1b2. A person's answer is
//! stored on this machine under a ref the asking tool reads; the thread records only the request's
//! status. A ref is used once, expires after 24 hours (:40), works only in the scope it was entered
//! for (v1 project, :371), and a ref saved for a sign-in page fills only that page's origin
//! (:397-406). Login and card items are bound to the asking thread too (:462-470) and are handed
//! only to a fill callback, never returned. A `file` request moves its value to an owner-only file
//! for the agent's own shell (:543-596), for at most an hour ([files]).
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
use super::store::{SecretStore, StoreError};
use files::{TurnFiles, write_value_file};
use held::HeldStore;

mod answer;
#[cfg(test)]
mod answer_slot_tests;
mod files;
#[cfg(test)]
mod files_tests;
mod fill;
mod held;
#[cfg(test)]
mod held_tests;
#[cfg(test)]
mod origin_tests;

const SECRET_REF_PREFIX: &str = "secret-ref:";
/// v1 `SECRET_REF_TTL_MS` (:40).
pub const SECRET_REF_TTL_MS: i64 = 24 * 60 * 60 * 1000;
/// How long a value delivered as a file may stay on disk (v1 kept it as long as a ref).
pub const SECRET_FILE_TTL_MS: i64 = 60 * 60 * 1000;
/// v1 `SIGN_IN_SECRET_MIN_LENGTH` (`secretRequest.ts:110-111`), in UTF-16 units like v1.
pub const SIGN_IN_SECRET_MIN_LENGTH: usize = 4;
/// A login with an authenticator keeps its code for ten minutes after the login fill (:497-504).
const CODE_AFTER_LOGIN_MS: i64 = 10 * 60 * 1000;
/// Complete code fills before the code item is spent: three (:506).
const CODE_EXTRA_FILLS: u32 = 2;
/// How long a login's password stays usable after a fill that typed only the username.
pub const PASSWORD_AFTER_USERNAME_MS: i64 = 10 * 60 * 1000;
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

/// A UTF-8 string whose backing bytes are explicitly zeroized on `Drop`. `Debug` is redacted.
#[derive(Clone, PartialEq, Eq)]
pub struct ZeroizingString(Vec<u8>);

impl ZeroizingString {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into().into_bytes())
    }

    pub fn as_str(&self) -> &str {
        std::str::from_utf8(&self.0).unwrap_or("")
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn into_inner_string(mut self) -> String {
        let bytes = std::mem::take(&mut self.0);
        String::from_utf8(bytes).unwrap_or_default()
    }
}

impl Drop for ZeroizingString {
    fn drop(&mut self) {
        self.0.fill(0);
        std::hint::black_box(&mut self.0);
        std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
    }
}

impl std::fmt::Debug for ZeroizingString {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ZeroizingString(<redacted>)")
    }
}

/// A secret value on its way to the one place it is used. Zeroized on drop; `Debug` is redacted.
#[derive(Clone, PartialEq, Eq)]
pub struct SecretValue(ZeroizingString);

impl SecretValue {
    pub fn new(value: impl Into<String>) -> Self {
        Self(ZeroizingString::new(value))
    }

    pub fn expose(&self) -> &str {
        self.0.as_str()
    }

    pub fn into_inner(self) -> String {
        self.0.into_inner_string()
    }
}

impl std::fmt::Debug for SecretValue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SecretValue(<redacted>)")
    }
}

/// Zeroizing login credential pair for native desktop and mobile app fills. `Debug` is redacted.
#[derive(Clone, PartialEq, Eq)]
pub struct AppLoginSecret {
    pub username: ZeroizingString,
    pub password: ZeroizingString,
}

impl std::fmt::Debug for AppLoginSecret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("AppLoginSecret(<redacted>)")
    }
}

/// v1 `LoginItem` (:74-78).
#[derive(PartialEq, Eq, Serialize, Deserialize)]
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

impl Drop for LoginItem {
    fn drop(&mut self) {
        zeroize::Zeroize::zeroize(&mut self.username);
        zeroize::Zeroize::zeroize(&mut self.password);
    }
}
impl zeroize::ZeroizeOnDrop for LoginItem {}

impl Drop for CardItem {
    fn drop(&mut self) {
        zeroize::Zeroize::zeroize(&mut self.number);
        zeroize::Zeroize::zeroize(&mut self.expiry_month);
        zeroize::Zeroize::zeroize(&mut self.expiry_year);
        zeroize::Zeroize::zeroize(&mut self.cvc);
        zeroize::Zeroize::zeroize(&mut self.name);
    }
}
impl zeroize::ZeroizeOnDrop for CardItem {}

/// v1 `LoginDelivery` (:93): what a fill achieved.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LoginDelivery {
    None,
    Partial,
    /// A login fill typed the username and is known not to have typed the password (a sign-in page
    /// that asks for the password on its next step).
    UsernameOnly,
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
    /// The scope of a value that another machine sent from its Vault: this thread alone.
    async fn other_vault_scope(&self, thread_id: &ThreadId) -> Result<String, LedgerError> {
        Ok(other_vault_scope(thread_id))
    }
    /// Records the request with its new `status` (v1 `secret_request.record`, :283-299). The
    /// request carries no value. Idempotent per request and status (v1 command id
    /// `secret-request:<id>:<status>`); a request no longer pending keeps its status.
    async fn record(
        &self,
        thread_id: &ThreadId,
        request: &SecretRequest,
    ) -> Result<(), LedgerError>;
}

/// See [SecretRequestLedger::other_vault_scope]. The intake records a sealed answer under the same text.
pub fn other_vault_scope(thread_id: &ThreadId) -> String {
    format!("other-vault:{}", thread_id.as_str())
}

/// Stage 2: reads a password manager reference (v1 `resolveSecret`, `secretResolver.ts:50-60`).
#[async_trait]
pub trait ReferenceReader: Send + Sync {
    async fn read(&self, reference: &SecretReference) -> Result<SecretValue, ()>;

    /// A reader that takes the process-wide read gate inside its own read (only this crate's sealed
    /// [super::GatedReader]s, so calling it directly cannot bypass the gate). When this is
    /// [Some], [read_reference] and secure-input answers read through *that* reader, without
    /// taking the gate a second time; the implementing reader's own [Self::read] is not called, so
    /// forwarding a gated reader here only delegates to it (review: no transferable token).
    fn admitted_reader(&self) -> Option<&dyn super::GatedReader> {
        None
    }

    /// [Self::read] with per-call options (budget, AWS profile, 1Password account and vault) and a
    /// value-free reason on failure. Readers without options keep this default.
    async fn read_with(
        &self,
        reference: &SecretReference,
        options: &super::ReadOptions,
    ) -> Result<SecretValue, super::ReadFailure> {
        let _ = options;
        self.read(reference)
            .await
            .map_err(|()| super::ReadFailure::unavailable())
    }

    /// Drops every value this reader keeps in memory (the 1Password process-start cache). A check
    /// calls it first so it reads fresh.
    fn forget_cached_values(&self) {}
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
        let permit = self.enter().await?;
        let value = reader.read(reference).await;
        drop(permit);
        value
    }

    /// A place among the running reads: at once when one is free, else after waiting (up to 128
    /// wait; more are refused). Held for the read; dropping it frees the place.
    pub async fn enter(&self) -> Result<tokio::sync::SemaphorePermit<'_>, ()> {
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
        Ok(permit)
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

    /// Whether an answer to this request is being taken in right now. Counts live handles: two
    /// answers ending together can leave the map's own entry behind.
    fn is_taken(name: &str) -> bool {
        answer_slots()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(name)
            .is_some_and(|lock| Arc::strong_count(lock) > 1)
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
    is_code: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    code_setup: Option<AuthenticatorSetup>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    code_fills: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    code_expires_at: Option<i64>,
    /// Set once a fill typed only the username: `value` holds the password alone, for one more
    /// fill before this time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    password_expires_at: Option<i64>,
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
    AppSecret,
    AppLogin,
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
    /// The same store, for the values it keeps in memory.
    held: Arc<HeldStore>,
    ledger: Arc<dyn SecretRequestLedger>,
    reader: Option<Arc<dyn ReferenceReader>>,
    /// The Vault items a person may pick ([SecretRequestAnswer::picks_saved_item]).
    saved_items: Option<super::SavedItems>,
    /// Process-wide, as v1's module-level limits (`secretResolver.ts:11-14`).
    admission: Arc<ReadAdmission>,
    salt: String,
    turn_files: Option<TurnFiles>,
    /// v1 `consumeLock` (:345-346). Held only around store calls, never across an await or a
    /// fill, so a held login fill never blocks another ref (v1 test "a held login fill does not
    /// block an unrelated secret"). The store's own lock ([SecretStore::consume_lock]), so every
    /// service sharing a store shares it and two instances never hand one ref out twice.
    consume_lock: Arc<Mutex<()>>,
    otp_handles: crate::otp_handle::OtpHandleStore,
    request_otp_handles: Mutex<HashMap<(String, String), crate::otp_handle::OtpHandle>>,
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

/// v1 `normalizeSecretOrigin` (`secretRequest.ts:100-108`), narrowed: the origin of an https URL,
/// or of an http URL on this machine (localhost, 127.0.0.1, [::1]). `None` for anything else, so a
/// value is never bound to a page that sends it unencrypted.
pub fn normalize_secret_origin(value: &str) -> Option<String> {
    let url = url::Url::parse(value.trim_matches(is_js_space)).ok()?;
    let allowed = url.scheme() == "https"
        || (url.scheme() == "http"
            && matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]")));
    allowed.then(|| url.origin().ascii_serialization())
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
        let turn_files = store.directory().map(TurnFiles::for_store);
        let consume_lock = store.consume_lock();
        let held = HeldStore::new(store);
        let service = Self {
            store: held.clone(),
            held,
            ledger,
            reader,
            saved_items: None,
            admission,
            salt,
            turn_files,
            consume_lock,
            otp_handles: crate::otp_handle::OtpHandleStore::new(),
            request_otp_handles: Mutex::new(HashMap::new()),
            now,
        };
        service.sweep();
        service.schedule_existing_files();
        Ok(service)
    }

    /// Opaque `[otp-handle:<id>]` verification code store bound to snapshot-pinned approvals.
    pub fn otp_handles(&self) -> &crate::otp_handle::OtpHandleStore {
        &self.otp_handles
    }

    /// Returns the opaque `[otp-handle:<id>]` minted when a sign-in `Code` secret request was
    /// answered, without exposing plaintext OTP bytes.
    pub fn saved_otp_handle(
        &self,
        thread_id: &ThreadId,
        request_id: &RequestId,
    ) -> Option<crate::otp_handle::OtpHandle> {
        self.request_otp_handles
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(&(
                thread_id.as_str().to_owned(),
                request_id.as_str().to_owned(),
            ))
            .cloned()
    }

    /// Issues an opaque `[otp-handle:<id>]` bound to `(thread_id, originating_origin)`.
    pub fn issue_otp_handle(
        &self,
        thread_id: &ThreadId,
        originating_origin: &str,
        code: SecretValue,
        ttl: std::time::Duration,
    ) -> Result<crate::otp_handle::OtpHandle, crate::otp_handle::OtpHandleError> {
        self.otp_handles
            .issue(thread_id, originating_origin, code, ttl)
    }

    /// Records an explicit snapshot-pinned approval accepting `handle` for the originating origin.
    pub fn approve_otp_handle(
        &self,
        handle: &crate::otp_handle::OtpHandle,
        thread_id: &ThreadId,
        pin: &crate::otp_handle::OtpSnapshotPin,
    ) -> Result<crate::otp_handle::OtpApprovalReceipt, crate::otp_handle::OtpHandleError> {
        self.otp_handles.approve(handle, thread_id, pin)
    }

    /// Generates a verification code from an origin-bound authenticator ref and mints an opaque
    /// `[otp-handle:<id>]` without returning plaintext OTP bytes.
    pub async fn issue_otp_handle_from_authenticator(
        &self,
        target: FillTarget<'_>,
        ttl: std::time::Duration,
    ) -> Result<crate::otp_handle::OtpHandle, SecretRequestError> {
        let now_ms = (self.now)().max(0) as u64;
        let issued: Mutex<Option<crate::otp_handle::OtpHandle>> = Mutex::new(None);
        let origin = target.origin.to_owned();
        let thread_id = target.thread_id.clone();
        let result = self
            .use_one_time_code(target, |setup| {
                let issued_slot = &issued;
                let otp_handles = &self.otp_handles;
                async move {
                    let Some(code) = super::authenticator::generate_code(&setup, now_ms) else {
                        return Err(SecretRequestError::new(Reason::ReadFailed));
                    };
                    let handle = otp_handles
                        .issue(&thread_id, &origin, SecretValue::new(code), ttl)
                        .map_err(|_| SecretRequestError::new(Reason::StoreFailed))?;
                    *issued_slot.lock().unwrap_or_else(|p| p.into_inner()) = Some(handle);
                    Ok(LoginDelivery::Complete)
                }
            })
            .await;
        match result {
            Ok(_) => issued
                .into_inner()
                .unwrap_or_else(|p| p.into_inner())
                .ok_or_else(|| SecretRequestError::new(Reason::StoreFailed)),
            Err(UseError::Secret(err)) | Err(UseError::Fill(err)) => Err(err),
        }
    }

    /// Let people answer with a saved Vault item.
    #[must_use]
    pub fn with_saved_items(mut self, items: super::SavedItems) -> Self {
        self.saved_items = Some(items);
        self
    }

    pub fn saved_items(&self) -> Option<&super::SavedItems> {
        self.saved_items.as_ref()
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
        self.answer_as(input, false).await
    }

    async fn answer_as(
        &self,
        input: SecretRequestAnswerInput,
        from_other_vault: bool,
    ) -> Result<(), SecretRequestError> {
        let span = tracing::info_span!(
            "SecretRequests.answer",
            thread_id = %input.thread_id,
            answer = answer_type(&input.answer)
        );
        // A handle, not the lock itself (answer_inner locks it later): from the start,
        // [Self::discard_answer] sees an answer that has not stored yet.
        let _in_progress = AnswerSlot::take(self.name_of(&input.thread_id, &input.request_id));
        self.answer_inner(input, from_other_vault)
            .instrument(span)
            .await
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
