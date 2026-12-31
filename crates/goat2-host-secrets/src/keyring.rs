//! Where the vault's master keys live.
//!
//! `GOAT2_VAULT_BACKEND` picks the place: `keyring`, `passphrase-kdf` (with
//! `GOAT2_VAULT_PASSPHRASE_SECRET`), `env-key` (with `GOAT2_VAULT_KEY_SECRET`, 64 hex digits),
//! `external-provider-only` or `ephemeral-memory-only`. Unset means the system keyring on macOS and
//! Windows, and on Linux when there is a desktop session bus. Everything else, including a value
//! this build does not know, means no vault: nothing here ever falls back to a key in a plain file.
//!
//! The two secret variables end in `_SECRET`, so the host's existing rules already keep them out of
//! every child process.

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicU8, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, Mutex, OnceLock, mpsc};
use std::time::{Duration, Instant};

use goat2_contracts::{HostSecret, KeychainTier, VaultBackendKind, assert_not_implemented};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use zeroize::{ZeroizeOnDrop, Zeroizing};

use crate::keyring_wrapped::WrappedKeyStore;
use crate::process_hardening::{LockedKey, harden_process};

mod backoff;
mod notes;
pub(crate) use notes::{Note, NoteKeychain, StagedKey, is_plain_id};

#[cfg(target_os = "linux")]
use crate::keyring_linux as platform;
#[cfg(target_os = "macos")]
use crate::keyring_macos as platform;
#[cfg(windows)]
use crate::keyring_windows as platform;

/// The service name of every keyring item this vault writes.
#[cfg_attr(
    not(any(target_os = "macos", target_os = "linux", windows)),
    allow(dead_code)
)]
pub(crate) const KEYRING_SERVICE: &str = "si.goat.goat2.vault";
/// Shorter passphrases are refused: a copied vault can be attacked offline.
const MIN_PASSPHRASE_CHARS: usize = 12;
/// How long an operation waits for the system keyring, which may be showing a dialog.
const KEYRING_WAIT: Duration = Duration::from_secs(5);
/// Threshold after which a host keychain/wallet lookup emits a non-blocking wait notice.
pub const KEYCHAIN_WAIT_NOTICE_THRESHOLD: Duration = Duration::from_millis(1500);

/// Classified failure from a macOS or system keychain/wallet probe.
/// Distinguishes biometric prompts and locked keychains from a genuinely missing credential.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Error)]
#[serde(rename_all = "snake_case")]
pub enum KeychainProbeFailure {
    #[error("No matching credential exists in the system keychain.")]
    CredentialMissing,
    #[error("The system keychain is locked and must be unlocked before reading credentials.")]
    KeychainLocked,
    #[error("Biometric or user authentication is required to access the system keychain.")]
    BiometricAuthRequired,
    #[error("System keychain interaction is not allowed in the current session.")]
    InteractionNotAllowed,
    #[error("This build lacks permission or entitlement to access the requested keychain.")]
    PermissionDenied,
    #[error("The system keychain lookup did not respond before the timeout.")]
    Timeout,
    #[error("The system keychain is unavailable.")]
    Unavailable,
}

/// Lifecycle phase of a structured non-blocking keychain wait notice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KeychainWaitPhase {
    Waiting,
    Cleared,
}

/// Structured non-blocking notice emitted when a host keychain/wallet lookup exceeds
/// [KEYCHAIN_WAIT_NOTICE_THRESHOLD], auto-cleared the instant the OS call resolves.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KeychainWaitNotice {
    pub operation_id: String,
    pub operation: String,
    pub phase: KeychainWaitPhase,
    pub elapsed_ms: u64,
    pub reason: String,
}

/// Result of probing the system keychain/wallet for a specific account.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KeychainProbeOutcome {
    /// A matching credential exists and was readable without error.
    Found,
    /// The keychain is unlocked and reachable, and no matching credential exists.
    Missing,
}

/// Non-blocking callback receiving [KeychainWaitNotice] lifecycle transitions.
pub type KeychainWaitCallback = Arc<dyn Fn(KeychainWaitNotice) + Send + Sync>;

static KEYCHAIN_WAIT_SUBSCRIBERS: LazyLock<Mutex<Vec<(u64, KeychainWaitCallback)>>> =
    LazyLock::new(|| Mutex::new(Vec::new()));
static NEXT_KEYCHAIN_WAIT_SUB_ID: AtomicU64 = AtomicU64::new(1);
static NEXT_KEYCHAIN_WAIT_OP_ID: AtomicU64 = AtomicU64::new(1);

/// Lifecycle-bound subscription to host keychain wait notices.
/// Automatically unregisters its callback when dropped.
pub struct KeychainWaitSubscription {
    id: u64,
}

impl std::fmt::Debug for KeychainWaitSubscription {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("KeychainWaitSubscription")
            .field("id", &self.id)
            .finish()
    }
}

impl Drop for KeychainWaitSubscription {
    fn drop(&mut self) {
        let mut subs = KEYCHAIN_WAIT_SUBSCRIBERS
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        subs.retain(|(id, _)| *id != self.id);
    }
}

/// Registers a lifecycle-bound non-blocking observer for host keychain wait notices.
pub fn subscribe_keychain_wait_notices(callback: KeychainWaitCallback) -> KeychainWaitSubscription {
    let id = NEXT_KEYCHAIN_WAIT_SUB_ID.fetch_add(1, Ordering::Relaxed);
    KEYCHAIN_WAIT_SUBSCRIBERS
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .push((id, callback));
    KeychainWaitSubscription { id }
}

/// Registers or clears the legacy process-wide non-blocking keychain wait-notice observer.
pub fn set_keychain_wait_callback(callback: Option<KeychainWaitCallback>) {
    let mut subs = KEYCHAIN_WAIT_SUBSCRIBERS
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    subs.retain(|(id, _)| *id != 0);
    if let Some(cb) = callback {
        subs.push((0, cb));
    }
}

/// Bounded non-blocking dispatcher for keychain wait notices so a slow subscriber never stalls
/// a live OS keychain lookup or its auto-clear notification.
static KEYCHAIN_WAIT_DISPATCH_TX: LazyLock<mpsc::SyncSender<KeychainWaitNotice>> =
    LazyLock::new(|| {
        let (tx, rx) = mpsc::sync_channel::<KeychainWaitNotice>(64);
        let _ = std::thread::Builder::new()
            .name("goat2-keyring-notices".into())
            .spawn(move || {
                while let Ok(notice) = rx.recv() {
                    let callbacks: Vec<KeychainWaitCallback> = KEYCHAIN_WAIT_SUBSCRIBERS
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .iter()
                        .map(|(_, cb)| cb.clone())
                        .collect();
                    for cb in callbacks {
                        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            cb(notice.clone());
                        }));
                    }
                }
            });
        tx
    });

fn emit_keychain_wait_notice(notice: KeychainWaitNotice) {
    match notice.phase {
        KeychainWaitPhase::Waiting => {
            tracing::warn!(
                operation_id = %notice.operation_id,
                operation = %notice.operation,
                elapsed_ms = notice.elapsed_ms,
                reason = %notice.reason,
                "host keychain lookup exceeded wait threshold"
            );
        }
        KeychainWaitPhase::Cleared => {
            tracing::info!(
                operation_id = %notice.operation_id,
                operation = %notice.operation,
                elapsed_ms = notice.elapsed_ms,
                reason = %notice.reason,
                "host keychain wait notice cleared"
            );
        }
    }
    let _ = KEYCHAIN_WAIT_DISPATCH_TX.try_send(notice);
}

/// Classifies a macOS Security.framework / LocalAuthentication `OSStatus` code.
/// Distinguishes `BiometricAuthRequired` and `KeychainLocked` from `CredentialMissing`.
pub fn classify_macos_status(code: i32) -> KeychainProbeFailure {
    match code {
        // errSecItemNotFound
        -25300 => KeychainProbeFailure::CredentialMissing,
        // errSecInteractionNotAllowed, errSecNotAvailable, errSecNoSuchKeychain
        -25308 | -25291 | -25294 => KeychainProbeFailure::KeychainLocked,
        // errSecAuthFailed, errSecUserCanceled, errSecPassphraseRequired,
        // errSecAuthRequired (-25322), LocalAuthentication LAError* (-1, -2, -4, -8)
        -25293 | -128 | -25260 | -25322 | -1 | -2 | -4 | -8 => {
            KeychainProbeFailure::BiometricAuthRequired
        }
        // errSecMissingEntitlement
        -34018 => KeychainProbeFailure::PermissionDenied,
        _ => KeychainProbeFailure::Unavailable,
    }
}

/// Classifies a Linux Secret Service (GNOME Keyring / KWallet) probe failure.
pub fn classify_linux_secret_service_error(
    locked: bool,
    prompt_required: bool,
) -> KeychainProbeFailure {
    if locked {
        KeychainProbeFailure::KeychainLocked
    } else if prompt_required {
        KeychainProbeFailure::BiometricAuthRequired
    } else {
        KeychainProbeFailure::Unavailable
    }
}

/// Classifies a Windows Credential Manager Win32 error code.
pub fn classify_windows_cred_error(code: u32) -> KeychainProbeFailure {
    match code {
        // ERROR_NOT_FOUND
        1168 => KeychainProbeFailure::CredentialMissing,
        // ERROR_CANCELLED (e.g. Windows Hello / interactive prompt canceled)
        1223 => KeychainProbeFailure::BiometricAuthRequired,
        // ERROR_ACCESS_DENIED, ERROR_LOGON_FAILURE
        5 | 1326 => KeychainProbeFailure::KeychainLocked,
        _ => KeychainProbeFailure::Unavailable,
    }
}

/// Runs a blocking keychain/wallet lookup on a worker thread, emitting a structured non-blocking
/// [KeychainWaitNotice] (`Waiting`) if the OS call exceeds `threshold`, and auto-emitting `Cleared`
/// the instant the call resolves or times out.
pub fn run_with_keychain_wait_notice<T, F, C>(
    operation: &str,
    threshold: Duration,
    timeout: Duration,
    on_notice: C,
    call: F,
) -> Result<T, KeychainProbeFailure>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, KeychainProbeFailure> + Send + 'static,
    C: Fn(KeychainWaitNotice) + Send + Sync + 'static,
{
    let op_id = format!(
        "kc-wait-{}",
        NEXT_KEYCHAIN_WAIT_OP_ID.fetch_add(1, Ordering::Relaxed)
    );
    let op_name = operation.to_owned();
    let started = Instant::now();
    let (send, receive) = mpsc::sync_channel(1);
    std::thread::Builder::new()
        .name("goat2-keyring-probe".into())
        .spawn(move || {
            let answer = std::panic::catch_unwind(std::panic::AssertUnwindSafe(call))
                .unwrap_or(Err(KeychainProbeFailure::Unavailable));
            let _ = send.send(answer);
        })
        .map_err(|_| KeychainProbeFailure::Unavailable)?;

    let first_wait = threshold.min(timeout);
    match receive.recv_timeout(first_wait) {
        Ok(answer) => return answer,
        Err(mpsc::RecvTimeoutError::Disconnected) => return Err(KeychainProbeFailure::Unavailable),
        Err(mpsc::RecvTimeoutError::Timeout) => {}
    }

    if timeout <= threshold {
        return Err(KeychainProbeFailure::Timeout);
    }

    let waiting_notice = KeychainWaitNotice {
        operation_id: op_id.clone(),
        operation: op_name.clone(),
        phase: KeychainWaitPhase::Waiting,
        elapsed_ms: started.elapsed().as_millis() as u64,
        reason: "keychain_lookup_pending".to_owned(),
    };
    emit_keychain_wait_notice(waiting_notice.clone());
    on_notice(waiting_notice);

    struct ClearOnDrop<C: Fn(KeychainWaitNotice)> {
        on_notice: C,
        op_id: String,
        op_name: String,
        started: Instant,
    }
    impl<C: Fn(KeychainWaitNotice)> Drop for ClearOnDrop<C> {
        fn drop(&mut self) {
            let cleared_notice = KeychainWaitNotice {
                operation_id: self.op_id.clone(),
                operation: self.op_name.clone(),
                phase: KeychainWaitPhase::Cleared,
                elapsed_ms: self.started.elapsed().as_millis() as u64,
                reason: "keychain_lookup_resolved".to_owned(),
            };
            emit_keychain_wait_notice(cleared_notice.clone());
            (self.on_notice)(cleared_notice);
        }
    }

    let _clear_guard = ClearOnDrop {
        on_notice,
        op_id,
        op_name,
        started,
    };

    let remaining = timeout.saturating_sub(started.elapsed());
    match receive.recv_timeout(remaining) {
        Ok(answer) => answer,
        Err(mpsc::RecvTimeoutError::Timeout) => Err(KeychainProbeFailure::Timeout),
        Err(mpsc::RecvTimeoutError::Disconnected) => Err(KeychainProbeFailure::Unavailable),
    }
}

/// A vault master key. It lives in locked memory, is wiped on drop, and has no `Clone`, `Copy`,
/// `Serialize` or `Display` (checked below).
pub struct VaultMasterKey(LockedKey);

impl VaultMasterKey {
    pub(crate) fn from_bytes(source: &mut [u8; 32]) -> Option<Self> {
        LockedKey::new(source).map(Self)
    }

    pub(crate) fn random() -> Option<Self> {
        let mut bytes = Zeroizing::new([0u8; 32]);
        SystemRandom::new().fill(bytes.as_mut()).ok()?;
        Self::from_bytes(&mut bytes)
    }

    pub(crate) fn from_slice(bytes: &[u8]) -> Option<Self> {
        let mut key = Zeroizing::new(<[u8; 32]>::try_from(bytes).ok()?);
        Self::from_bytes(&mut key)
    }

    pub(crate) fn expose_master_key(&self) -> &[u8; 32] {
        self.0.bytes()
    }

    fn same_as(&self, other: &Self) -> bool {
        self.expose_master_key()
            .iter()
            .zip(other.expose_master_key())
            .fold(0u8, |diff, (a, b)| diff | (a ^ b))
            == 0
    }
}

impl ZeroizeOnDrop for VaultMasterKey {}

impl std::fmt::Debug for VaultMasterKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("VaultMasterKey(<redacted>)")
    }
}

assert_not_implemented!(VaultMasterKey: Clone, Copy, serde::Serialize, std::fmt::Display);

/// The key's place cannot be used now: locked, missing, refused or too slow.
/// Carries the classified [KeychainProbeFailure] so callers can distinguish
/// biometric prompts and locked keychains from a missing credential.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct KeyStoreUnavailable {
    pub(crate) failure: KeychainProbeFailure,
}

impl KeyStoreUnavailable {
    pub(crate) const fn new(failure: KeychainProbeFailure) -> Self {
        Self { failure }
    }

    pub(crate) const fn unavailable() -> Self {
        Self {
            failure: KeychainProbeFailure::Unavailable,
        }
    }
}

impl From<KeychainProbeFailure> for KeyStoreUnavailable {
    fn from(failure: KeychainProbeFailure) -> Self {
        Self { failure }
    }
}

/// Names one key: the vault's folder and id, the key's epoch and its own random id. Every new key
/// has a new id, so a late write or a cached copy can never stand in for another key.
#[derive(Debug, Clone, Copy)]
pub(crate) struct KeySlot<'a> {
    pub dir: &'a Path,
    pub vault_id: &'a str,
    pub epoch: u64,
    pub key_id: &'a str,
}

pub(crate) trait KeyStore: Send + Sync {
    fn kind(&self) -> VaultBackendKind;
    /// `None` when the place works and has no such key.
    fn load(
        &self,
        slot: KeySlot<'_>,
        tier: Option<KeychainTier>,
    ) -> Result<Option<VaultMasterKey>, KeyStoreUnavailable>;
    /// Replaces the key in this slot and says which keychain took it.
    fn store(
        &self,
        slot: KeySlot<'_>,
        key: &VaultMasterKey,
    ) -> Result<Option<KeychainTier>, KeyStoreUnavailable>;
    fn delete(
        &self,
        slot: KeySlot<'_>,
        tier: Option<KeychainTier>,
    ) -> Result<(), KeyStoreUnavailable>;
    /// [Self::delete] for a key whose keychain is not known: Ok only when no keychain holds it any more.
    fn delete_everywhere(&self, slot: KeySlot<'_>) -> Result<(), KeyStoreUnavailable>;
    /// None only when the place answers and has no such entry.
    fn load_note(&self, note: Note<'_>) -> Result<Option<Zeroizing<Vec<u8>>>, KeyStoreUnavailable>;
    /// Replaces the entry in one step: a crash leaves the old one or the new one.
    fn store_note(&self, note: Note<'_>, bytes: &[u8]) -> Result<(), KeyStoreUnavailable>;
    fn delete_note(&self, note: Note<'_>) -> Result<(), KeyStoreUnavailable>;
}

/// Which place to use, for [crate::ManagedSecretsVault::open_with_backend].
pub enum VaultBackend {
    Keyring,
    PassphraseKdf(HostSecret<String>),
    EnvKey(HostSecret<[u8; 32]>),
    ExternalProviderOnly,
    EphemeralMemory,
    /// Nothing usable is configured.
    Unconfigured,
}

impl std::fmt::Debug for VaultBackend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Keyring => "Keyring",
            Self::PassphraseKdf(_) => "PassphraseKdf(<redacted>)",
            Self::EnvKey(_) => "EnvKey(<redacted>)",
            Self::ExternalProviderOnly => "ExternalProviderOnly",
            Self::EphemeralMemory => "EphemeralMemory",
            Self::Unconfigured => "Unconfigured",
        })
    }
}

/// The configuration [VaultBackend::from_environment] reads, apart from the process so tests can
/// give their own.
#[derive(Default)]
struct BackendSettings {
    /// `Some(None)`: set, and not text.
    name: Option<Option<String>>,
    key: Option<Zeroizing<String>>,
    passphrase: Option<Zeroizing<String>>,
    /// macOS and Windows always; Linux with a session bus.
    has_system_keyring: bool,
}

impl VaultBackend {
    pub fn from_environment() -> Self {
        let secret = |name: &str| std::env::var(name).ok().map(Zeroizing::new);
        let session_bus =
            || std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_some_and(|v| !v.is_empty());
        Self::from_settings(BackendSettings {
            name: std::env::var_os("GOAT2_VAULT_BACKEND").map(|v| v.into_string().ok()),
            key: secret("GOAT2_VAULT_KEY_SECRET"),
            passphrase: secret("GOAT2_VAULT_PASSPHRASE_SECRET"),
            has_system_keyring: cfg!(any(target_os = "macos", windows))
                || (cfg!(target_os = "linux") && session_bus()),
        })
    }

    fn from_settings(settings: BackendSettings) -> Self {
        let kind = match &settings.name {
            None if settings.has_system_keyring => Some(VaultBackendKind::Keyring),
            None => None,
            Some(name) => name.as_deref().and_then(VaultBackendKind::parse),
        };
        match kind {
            Some(VaultBackendKind::Keyring) => Self::Keyring,
            Some(VaultBackendKind::ExternalProviderOnly) => Self::ExternalProviderOnly,
            Some(VaultBackendKind::EphemeralMemoryOnly) => Self::EphemeralMemory,
            Some(VaultBackendKind::EnvKey) => settings
                .key
                .and_then(|hex| parse_hex_key(&hex))
                .map_or(Self::Unconfigured, |key| Self::EnvKey(HostSecret::new(key))),
            Some(VaultBackendKind::PassphraseKdf) => settings
                .passphrase
                .filter(|text| text.chars().count() >= MIN_PASSPHRASE_CHARS)
                .map_or(Self::Unconfigured, |mut text| {
                    Self::PassphraseKdf(HostSecret::new(std::mem::take(&mut *text)))
                }),
            None => Self::Unconfigured,
        }
    }

    /// The keys of this backend; `None` when it keeps no local secrets.
    pub(crate) fn into_keys(self) -> Option<Arc<VaultKeys>> {
        let store: Box<dyn KeyStore> = match self {
            Self::Keyring => Box::new(SystemKeyring),
            Self::PassphraseKdf(passphrase) => Box::new(WrappedKeyStore::passphrase(passphrase)),
            Self::EnvKey(key) => Box::new(WrappedKeyStore::env_key(key)),
            Self::EphemeralMemory => Box::new(EphemeralKeys),
            Self::ExternalProviderOnly | Self::Unconfigured => return None,
        };
        Some(Arc::new(VaultKeys::new(store)))
    }
}

fn parse_hex_key(hex: &str) -> Option<[u8; 32]> {
    let hex = hex.trim().as_bytes();
    if hex.len() != 64 {
        return None;
    }
    let digit = |b: u8| {
        char::from(b)
            .to_digit(16)
            .and_then(|d| u8::try_from(d).ok())
    };
    let mut key = Zeroizing::new([0u8; 32]);
    for (byte, pair) in key.iter_mut().zip(hex.chunks_exact(2)) {
        *byte = (digit(pair[0])? << 4) | digit(pair[1])?;
    }
    Some(*key)
}

/// The process's configured backend, read once.
pub(crate) fn default_keys() -> Option<Arc<VaultKeys>> {
    static KEYS: OnceLock<Option<Arc<VaultKeys>>> = OnceLock::new();
    KEYS.get_or_init(|| {
        let backend = VaultBackend::from_environment();
        let name = format!("{backend:?}");
        let keys = backend.into_keys();
        if keys.is_none() {
            tracing::warn!(
                backend = name,
                "no usable secret vault backend; set GOAT2_VAULT_BACKEND to store secrets on this host"
            );
        }
        keys
    })
    .clone()
}

/// A backend's keys, each loaded once per process and then kept in locked memory.
pub(crate) struct VaultKeys {
    store: Box<dyn KeyStore>,
    /// By key id.
    loaded: Mutex<HashMap<String, Arc<VaultMasterKey>>>,
    /// Last classified keychain/wallet probe failure observed on a real key operation.
    last_failure: Mutex<Option<KeychainProbeFailure>>,
    /// The highest generation seen, by the name of its counter.
    generations: Mutex<HashMap<String, u64>>,
    /// Staging entries this process has dealt with, each with the active key's id at that time.
    quiet_staging: Mutex<HashMap<String, String>>,
    /// A person locked the Vault ([crate::vault::ManagedSecretsVault::lock]).
    pub(crate) person_lock: crate::vault::PersonLock,
    pub(crate) login_checks: crate::vault::LoginChecks,
    backoff: backoff::Backoff,
}

impl VaultKeys {
    pub(crate) fn new(store: Box<dyn KeyStore>) -> Self {
        Self {
            store,
            loaded: Mutex::default(),
            last_failure: Mutex::new(None),
            generations: Mutex::default(),
            quiet_staging: Mutex::default(),
            person_lock: Default::default(),
            login_checks: Default::default(),
            backoff: Default::default(),
        }
    }

    pub(crate) fn kind(&self) -> VaultBackendKind {
        self.store.kind()
    }

    pub(crate) fn last_failure(&self) -> Option<KeychainProbeFailure> {
        *self.last_failure.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn record_result<T>(
        &self,
        result: Result<T, KeyStoreUnavailable>,
    ) -> Result<T, KeyStoreUnavailable> {
        let failure = result.as_ref().err().map(|error| error.failure);
        *self.last_failure.lock().unwrap_or_else(|p| p.into_inner()) = failure;
        result
    }

    fn loaded(&self) -> std::sync::MutexGuard<'_, HashMap<String, Arc<VaultMasterKey>>> {
        self.loaded.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub(crate) fn load(
        &self,
        slot: KeySlot<'_>,
        tier: Option<KeychainTier>,
    ) -> Result<Option<Arc<VaultMasterKey>>, KeyStoreUnavailable> {
        if let Some(key) = self.loaded().get(slot.key_id) {
            *self.last_failure.lock().unwrap_or_else(|p| p.into_inner()) = None;
            return Ok(Some(key.clone()));
        }
        self.backoff.check(Instant::now())?;
        harden_process();
        let answer = self.store.load(slot, tier);
        self.backoff.note(&answer, Instant::now());
        let Some(key) = self.record_result(answer)? else {
            return Ok(None);
        };
        if let Some(tier) = tier {
            tracing::info!(keychain_tier = tier.as_str(), "secret vault key loaded");
        }
        let key = Arc::new(key);
        self.loaded().insert(slot.key_id.to_owned(), key.clone());
        Ok(Some(key))
    }

    /// A new random key in this slot, read back before it counts.
    pub(crate) fn create(
        &self,
        slot: KeySlot<'_>,
    ) -> Result<(Arc<VaultMasterKey>, Option<KeychainTier>), KeyStoreUnavailable> {
        harden_process();
        let key = VaultMasterKey::random().ok_or(KeyStoreUnavailable::unavailable())?;
        let tier = self.record_result(self.store.store(slot, &key))?;
        let kept = self
            .record_result(self.store.load(slot, tier))?
            .ok_or(KeyStoreUnavailable::unavailable())?;
        if !kept.same_as(&key) {
            return self.record_result(Err(KeyStoreUnavailable::unavailable()));
        }
        if tier == Some(KeychainTier::LoginKeychain) {
            tracing::warn!(
                keychain_tier = KeychainTier::LoginKeychain.as_str(),
                "this build has no keychain entitlement; the secret vault key is in the login keychain"
            );
        }
        let key = Arc::new(key);
        self.loaded().insert(slot.key_id.to_owned(), key.clone());
        Ok((key, tier))
    }

    pub(crate) fn delete(
        &self,
        slot: KeySlot<'_>,
        tier: Option<KeychainTier>,
    ) -> Result<(), KeyStoreUnavailable> {
        self.loaded().remove(slot.key_id);
        self.record_result(self.store.delete(slot, tier))
    }
}

/// Runs work that may block. On a multi-thread runtime the worker hands its other tasks on first,
/// so a slow keyring does not stall them.
pub(crate) fn blocking<T>(work: impl FnOnce() -> T) -> T {
    let on_worker = tokio::runtime::Handle::try_current()
        .is_ok_and(|h| h.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread);
    if on_worker {
        tokio::task::block_in_place(work)
    } else {
        work()
    }
}

/// Calls given up on and still running. While there is one, the keyring is taken as unavailable
/// at once: more calls would only queue behind the same dialog.
static GIVEN_UP: AtomicUsize = AtomicUsize::new(0);

/// Runs one system keyring call on its own thread and waits at most `wait` for it.
/// Emits a structured non-blocking wait notice after [KEYCHAIN_WAIT_NOTICE_THRESHOLD],
/// auto-clearing the instant the OS call resolves or times out.
fn bounded<T: Send + 'static>(
    wait: Duration,
    given_up: &'static AtomicUsize,
    call: impl FnOnce() -> Result<T, KeyStoreUnavailable> + Send + 'static,
) -> Result<T, KeyStoreUnavailable> {
    const RUNNING: u8 = 0;
    const FINISHED: u8 = 1;
    const GIVEN_UP_ON: u8 = 2;
    if given_up.load(Ordering::SeqCst) > 0 {
        return Err(KeyStoreUnavailable::new(KeychainProbeFailure::Timeout));
    }
    let started = Instant::now();
    let state = Arc::new(AtomicU8::new(RUNNING));
    let (send, receive) = mpsc::sync_channel(1);
    let thread_state = state.clone();
    std::thread::Builder::new()
        .name("goat2-keyring".into())
        .spawn(move || {
            let answer = std::panic::catch_unwind(std::panic::AssertUnwindSafe(call))
                .unwrap_or(Err(KeyStoreUnavailable::unavailable()));
            let _ = send.send(answer);
            if thread_state.swap(FINISHED, Ordering::SeqCst) == GIVEN_UP_ON {
                given_up.fetch_sub(1, Ordering::SeqCst);
            }
        })
        .map_err(|_| KeyStoreUnavailable::unavailable())?;
    let first_wait = wait.min(KEYCHAIN_WAIT_NOTICE_THRESHOLD);
    if let Ok(answer) = receive.recv_timeout(first_wait) {
        return answer;
    }
    let waited = if wait <= KEYCHAIN_WAIT_NOTICE_THRESHOLD {
        Err(mpsc::RecvTimeoutError::Timeout)
    } else {
        let wait_op_id = format!(
            "kc-wait-{}",
            NEXT_KEYCHAIN_WAIT_OP_ID.fetch_add(1, Ordering::Relaxed)
        );
        emit_keychain_wait_notice(KeychainWaitNotice {
            operation_id: wait_op_id.clone(),
            operation: "system_keyring".to_owned(),
            phase: KeychainWaitPhase::Waiting,
            elapsed_ms: started.elapsed().as_millis() as u64,
            reason: "keychain_lookup_pending".to_owned(),
        });
        struct ClearBoundedNotice {
            op_id: String,
            started: Instant,
        }
        impl Drop for ClearBoundedNotice {
            fn drop(&mut self) {
                emit_keychain_wait_notice(KeychainWaitNotice {
                    operation_id: self.op_id.clone(),
                    operation: "system_keyring".to_owned(),
                    phase: KeychainWaitPhase::Cleared,
                    elapsed_ms: self.started.elapsed().as_millis() as u64,
                    reason: "keychain_lookup_resolved".to_owned(),
                });
            }
        }
        let _clear = ClearBoundedNotice {
            op_id: wait_op_id,
            started,
        };
        let remaining = wait.saturating_sub(started.elapsed());
        if remaining.is_zero() {
            Err(mpsc::RecvTimeoutError::Timeout)
        } else {
            receive.recv_timeout(remaining)
        }
    };
    if let Ok(answer) = waited {
        return answer;
    }
    given_up.fetch_add(1, Ordering::SeqCst);
    if state
        .compare_exchange(RUNNING, GIVEN_UP_ON, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        // It finished between the timeout and here.
        given_up.fetch_sub(1, Ordering::SeqCst);
    }
    tracing::warn!("the system keyring did not answer in time");
    Err(KeyStoreUnavailable::new(KeychainProbeFailure::Timeout))
}

/// Probes the live OS keychain/wallet for `account`, distinguishing
/// `BiometricAuthRequired` and `KeychainLocked` from `CredentialMissing`.
pub fn probe_system_keychain(
    account: &str,
    tier: Option<KeychainTier>,
) -> Result<KeychainProbeOutcome, KeychainProbeFailure> {
    let account = account.to_owned();
    match bounded(KEYRING_WAIT, &GIVEN_UP, move || {
        platform::load(&account, tier)
    }) {
        Ok(Some(_)) => Ok(KeychainProbeOutcome::Found),
        Ok(None) => Ok(KeychainProbeOutcome::Missing),
        Err(err) => Err(err.failure),
    }
}

struct SystemKeyring;

fn account(slot: KeySlot<'_>) -> String {
    format!("{}:{}:{}", slot.vault_id, slot.epoch, slot.key_id)
}

impl KeyStore for SystemKeyring {
    fn kind(&self) -> VaultBackendKind {
        VaultBackendKind::Keyring
    }

    fn load(
        &self,
        slot: KeySlot<'_>,
        tier: Option<KeychainTier>,
    ) -> Result<Option<VaultMasterKey>, KeyStoreUnavailable> {
        let account = account(slot);
        let Some(bytes) = bounded(KEYRING_WAIT, &GIVEN_UP, move || {
            platform::load(&account, tier)
        })?
        else {
            return Ok(None);
        };
        VaultMasterKey::from_slice(&bytes)
            .map(Some)
            .ok_or(KeyStoreUnavailable::unavailable())
    }

    fn store(
        &self,
        slot: KeySlot<'_>,
        key: &VaultMasterKey,
    ) -> Result<Option<KeychainTier>, KeyStoreUnavailable> {
        let account = account(slot);
        let bytes = Zeroizing::new(*key.expose_master_key());
        bounded(KEYRING_WAIT, &GIVEN_UP, move || {
            platform::store(&account, bytes.as_ref())
        })
    }

    fn delete(
        &self,
        slot: KeySlot<'_>,
        tier: Option<KeychainTier>,
    ) -> Result<(), KeyStoreUnavailable> {
        let account = account(slot);
        bounded(KEYRING_WAIT, &GIVEN_UP, move || {
            platform::delete(&account, tier)
        })
    }

    fn delete_everywhere(&self, slot: KeySlot<'_>) -> Result<(), KeyStoreUnavailable> {
        let account = account(slot);
        bounded(KEYRING_WAIT, &GIVEN_UP, move || {
            note_entries::delete_everywhere(&account)
        })
    }

    fn load_note(&self, note: Note<'_>) -> Result<Option<Zeroizing<Vec<u8>>>, KeyStoreUnavailable> {
        let (name, keychain) = (note.name.to_owned(), note.keychain);
        bounded(KEYRING_WAIT, &GIVEN_UP, move || {
            note_entries::load_note(&name, keychain)
        })
    }

    fn store_note(&self, note: Note<'_>, bytes: &[u8]) -> Result<(), KeyStoreUnavailable> {
        let (name, keychain) = (note.name.to_owned(), note.keychain);
        let bytes = bytes.to_vec();
        bounded(KEYRING_WAIT, &GIVEN_UP, move || {
            note_entries::store_note(&name, &bytes, keychain)
        })
    }

    fn delete_note(&self, note: Note<'_>) -> Result<(), KeyStoreUnavailable> {
        let (name, keychain) = (note.name.to_owned(), note.keychain);
        bounded(KEYRING_WAIT, &GIVEN_UP, move || {
            note_entries::delete_note(&name, keychain)
        })
    }
}

#[cfg(target_os = "macos")]
use platform as note_entries;

/// Where there is one keyring, a note is an entry like a key. Storing one replaces it in one step.
#[cfg(not(target_os = "macos"))]
mod note_entries {
    use super::*;

    pub(super) fn delete_everywhere(account: &str) -> Result<(), KeyStoreUnavailable> {
        platform::delete(account, None)
    }

    pub(super) fn load_note(
        name: &str,
        _: NoteKeychain,
    ) -> Result<Option<Zeroizing<Vec<u8>>>, KeyStoreUnavailable> {
        platform::load(name, None)
    }

    pub(super) fn store_note(
        name: &str,
        bytes: &[u8],
        _: NoteKeychain,
    ) -> Result<(), KeyStoreUnavailable> {
        platform::store(name, bytes).map(|_| ())
    }

    pub(super) fn delete_note(name: &str, _: NoteKeychain) -> Result<(), KeyStoreUnavailable> {
        platform::delete(name, None)
    }
}

/// Systems without a keyring this build knows.
#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
mod platform {
    use super::*;

    pub(crate) fn load(
        _: &str,
        _: Option<KeychainTier>,
    ) -> Result<Option<Zeroizing<Vec<u8>>>, KeyStoreUnavailable> {
        Err(KeyStoreUnavailable::unavailable())
    }
    pub(crate) fn store(_: &str, _: &[u8]) -> Result<Option<KeychainTier>, KeyStoreUnavailable> {
        Err(KeyStoreUnavailable::unavailable())
    }
    pub(crate) fn delete(_: &str, _: Option<KeychainTier>) -> Result<(), KeyStoreUnavailable> {
        Err(KeyStoreUnavailable::unavailable())
    }
}

/// Keys that end with the process.
struct EphemeralKeys;

/// By key id.
type KeysInMemory = HashMap<String, Zeroizing<[u8; 32]>>;

static EPHEMERAL: LazyLock<Mutex<KeysInMemory>> = LazyLock::new(Mutex::default);

impl KeyStore for EphemeralKeys {
    fn kind(&self) -> VaultBackendKind {
        VaultBackendKind::EphemeralMemoryOnly
    }

    fn load(
        &self,
        slot: KeySlot<'_>,
        _tier: Option<KeychainTier>,
    ) -> Result<Option<VaultMasterKey>, KeyStoreUnavailable> {
        let keys = EPHEMERAL.lock().unwrap_or_else(|p| p.into_inner());
        keys.get(slot.key_id)
            .map(|key| {
                VaultMasterKey::from_slice(key.as_ref()).ok_or(KeyStoreUnavailable::unavailable())
            })
            .transpose()
    }

    fn store(
        &self,
        slot: KeySlot<'_>,
        key: &VaultMasterKey,
    ) -> Result<Option<KeychainTier>, KeyStoreUnavailable> {
        EPHEMERAL.lock().unwrap_or_else(|p| p.into_inner()).insert(
            slot.key_id.to_owned(),
            Zeroizing::new(*key.expose_master_key()),
        );
        Ok(None)
    }

    fn delete(
        &self,
        slot: KeySlot<'_>,
        _tier: Option<KeychainTier>,
    ) -> Result<(), KeyStoreUnavailable> {
        EPHEMERAL
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(slot.key_id);
        Ok(())
    }

    fn delete_everywhere(&self, slot: KeySlot<'_>) -> Result<(), KeyStoreUnavailable> {
        self.delete(slot, None)
    }

    // Nothing of this vault outlives the process, so there is no older copy and no key to clean up.
    fn load_note(&self, _: Note<'_>) -> Result<Option<Zeroizing<Vec<u8>>>, KeyStoreUnavailable> {
        Ok(None)
    }

    fn store_note(&self, _: Note<'_>, _: &[u8]) -> Result<(), KeyStoreUnavailable> {
        Ok(())
    }

    fn delete_note(&self, _: Note<'_>) -> Result<(), KeyStoreUnavailable> {
        Ok(())
    }
}

#[cfg(test)]
#[path = "keyring_tests.rs"]
pub(crate) mod tests;
