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
use std::sync::atomic::{AtomicU8, AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, Mutex, OnceLock, mpsc};
use std::time::Duration;

use goat2_contracts::{HostSecret, KeychainTier, VaultBackendKind, assert_not_implemented};
use ring::rand::{SecureRandom, SystemRandom};
use zeroize::{ZeroizeOnDrop, Zeroizing};

use crate::keyring_wrapped::WrappedKeyStore;
use crate::process_hardening::{LockedKey, harden_process};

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
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct KeyStoreUnavailable;

/// Names one key: the vault's folder and id, and the key's epoch.
#[derive(Debug, Clone, Copy)]
pub(crate) struct KeySlot<'a> {
    pub dir: &'a Path,
    pub vault_id: &'a str,
    pub epoch: u64,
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
    loaded: Mutex<HashMap<(String, u64), Arc<VaultMasterKey>>>,
}

impl VaultKeys {
    pub(crate) fn new(store: Box<dyn KeyStore>) -> Self {
        Self {
            store,
            loaded: Mutex::default(),
        }
    }

    pub(crate) fn kind(&self) -> VaultBackendKind {
        self.store.kind()
    }

    fn loaded(&self) -> std::sync::MutexGuard<'_, HashMap<(String, u64), Arc<VaultMasterKey>>> {
        self.loaded.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub(crate) fn load(
        &self,
        slot: KeySlot<'_>,
        tier: Option<KeychainTier>,
    ) -> Result<Option<Arc<VaultMasterKey>>, KeyStoreUnavailable> {
        let name = (slot.vault_id.to_owned(), slot.epoch);
        if let Some(key) = self.loaded().get(&name) {
            return Ok(Some(key.clone()));
        }
        harden_process();
        let Some(key) = self.store.load(slot, tier)? else {
            return Ok(None);
        };
        if let Some(tier) = tier {
            tracing::info!(keychain_tier = tier.as_str(), "secret vault key loaded");
        }
        let key = Arc::new(key);
        self.loaded().insert(name, key.clone());
        Ok(Some(key))
    }

    /// A new random key in this slot, read back before it counts.
    pub(crate) fn create(
        &self,
        slot: KeySlot<'_>,
    ) -> Result<(Arc<VaultMasterKey>, Option<KeychainTier>), KeyStoreUnavailable> {
        harden_process();
        let key = VaultMasterKey::random().ok_or(KeyStoreUnavailable)?;
        let tier = self.store.store(slot, &key)?;
        let kept = self.store.load(slot, tier)?.ok_or(KeyStoreUnavailable)?;
        if !kept.same_as(&key) {
            return Err(KeyStoreUnavailable);
        }
        if tier == Some(KeychainTier::LoginKeychain) {
            tracing::warn!(
                keychain_tier = KeychainTier::LoginKeychain.as_str(),
                "this build has no keychain entitlement; the secret vault key is in the login keychain"
            );
        }
        let key = Arc::new(key);
        self.loaded()
            .insert((slot.vault_id.to_owned(), slot.epoch), key.clone());
        Ok((key, tier))
    }

    pub(crate) fn delete(
        &self,
        slot: KeySlot<'_>,
        tier: Option<KeychainTier>,
    ) -> Result<(), KeyStoreUnavailable> {
        self.loaded()
            .remove(&(slot.vault_id.to_owned(), slot.epoch));
        self.store.delete(slot, tier)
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
fn bounded<T: Send + 'static>(
    wait: Duration,
    given_up: &'static AtomicUsize,
    call: impl FnOnce() -> Result<T, KeyStoreUnavailable> + Send + 'static,
) -> Result<T, KeyStoreUnavailable> {
    const RUNNING: u8 = 0;
    const FINISHED: u8 = 1;
    const GIVEN_UP_ON: u8 = 2;
    if given_up.load(Ordering::SeqCst) > 0 {
        return Err(KeyStoreUnavailable);
    }
    let state = Arc::new(AtomicU8::new(RUNNING));
    let (send, receive) = mpsc::sync_channel(1);
    let thread_state = state.clone();
    std::thread::Builder::new()
        .name("goat2-keyring".into())
        .spawn(move || {
            let answer = std::panic::catch_unwind(std::panic::AssertUnwindSafe(call))
                .unwrap_or(Err(KeyStoreUnavailable));
            let _ = send.send(answer);
            if thread_state.swap(FINISHED, Ordering::SeqCst) == GIVEN_UP_ON {
                given_up.fetch_sub(1, Ordering::SeqCst);
            }
        })
        .map_err(|_| KeyStoreUnavailable)?;
    if let Ok(answer) = receive.recv_timeout(wait) {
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
    Err(KeyStoreUnavailable)
}

struct SystemKeyring;

fn account(slot: KeySlot<'_>) -> String {
    format!("{}:{}", slot.vault_id, slot.epoch)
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
            .ok_or(KeyStoreUnavailable)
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
}

/// Systems without a keyring this build knows.
#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
mod platform {
    use super::*;

    pub(crate) fn load(
        _: &str,
        _: Option<KeychainTier>,
    ) -> Result<Option<Zeroizing<Vec<u8>>>, KeyStoreUnavailable> {
        Err(KeyStoreUnavailable)
    }
    pub(crate) fn store(_: &str, _: &[u8]) -> Result<Option<KeychainTier>, KeyStoreUnavailable> {
        Err(KeyStoreUnavailable)
    }
    pub(crate) fn delete(_: &str, _: Option<KeychainTier>) -> Result<(), KeyStoreUnavailable> {
        Err(KeyStoreUnavailable)
    }
}

/// Keys that end with the process.
struct EphemeralKeys;

type KeysInMemory = HashMap<(String, u64), Zeroizing<[u8; 32]>>;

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
        keys.get(&(slot.vault_id.to_owned(), slot.epoch))
            .map(|key| VaultMasterKey::from_slice(key.as_ref()).ok_or(KeyStoreUnavailable))
            .transpose()
    }

    fn store(
        &self,
        slot: KeySlot<'_>,
        key: &VaultMasterKey,
    ) -> Result<Option<KeychainTier>, KeyStoreUnavailable> {
        EPHEMERAL.lock().unwrap_or_else(|p| p.into_inner()).insert(
            (slot.vault_id.to_owned(), slot.epoch),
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
            .remove(&(slot.vault_id.to_owned(), slot.epoch));
        Ok(())
    }
}

#[cfg(test)]
#[path = "keyring_tests.rs"]
pub(crate) mod tests;
