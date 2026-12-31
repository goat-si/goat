//! Sealed records on disk (or in memory), the state file, and the locks around them.
//!
//! `vault-state.json` holds the folder's version and names the master key's epoch. The version is 2 until the first typed
//! item is written, then 3: an older GOAT refuses that and so never rewrites a list whose fields it does not know. It is sealed
//! against edits: its `check` field only opens under the active key with exactly the other fields.
//! Existing state always needs its existing key; a missing key is never replaced.
//!
//! Every operation takes this process's lock for the folder, then `vault.lock` for other
//! processes, and reads the state only after that.
//!
//! An older copy of the folder is refused ([generation]).

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use base64::Engine as _;
use goat2_contracts::{HostSecret, KeychainTier, VaultBackendKind, VaultLockStatus};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use super::VaultError;
use super::envelope::{self, Binding, Format};
use super::items::VaultItem;
use crate::keyring::{
    KeySlot, KeyStoreUnavailable, StagedKey, VaultKeys, VaultMasterKey, blocking, is_plain_id,
};
use crate::keyring_wrapped::WrappedKeyStore;
use crate::migration;
use crate::store::{read_value, write_verified};

mod generation;

use generation::{ItemMark, strictness};

pub(crate) const STATE_FILE: &str = "vault-state.json";
const LOCK_FILE: &str = "vault.lock";
/// Sealed records end with this; plaintext ones, from before version 2, end with `.bin`.
pub(crate) const RECORD_SUFFIX: &str = ".vault";
const LOCK_WAIT: Duration = Duration::from_secs(5);
/// The state is a few hundred bytes; a longer file is not ours.
const MAX_STATE_BYTES: usize = 16 * 1024;

impl From<KeyStoreUnavailable> for VaultError {
    fn from(_: KeyStoreUnavailable) -> Self {
        Self::Unavailable
    }
}

/// One record: its store name and what it is bound to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RecordRef {
    /// Without a suffix: `<name>.vault` is the sealed file, `<name>.bin` the plaintext one.
    pub name: String,
    pub secret_id: String,
    pub kind: String,
    pub origin: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct EpochKey {
    pub epoch: u64,
    /// Random, and part of where the key is kept ([KeySlot]).
    pub key_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keychain_tier: Option<KeychainTier>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum MigrationState {
    InProgress,
    Complete,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct VaultState {
    pub schema_version: u32,
    pub vault_id: String,
    pub backend: VaultBackendKind,
    pub active: EpochKey,
    /// The previous key while records still move off it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retiring: Option<EpochKey>,
    pub migration: MigrationState,
    check: String,
}

impl EpochKey {
    /// The id names a file under some backends, and is read before the state is checked.
    fn id_is_ours(&self) -> bool {
        is_plain_id(&self.key_id)
    }
}

fn new_id() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}

impl VaultState {
    /// Every field but the check, as the text the check is bound to.
    fn bound_text(&self) -> Result<String, VaultError> {
        let bare = Self {
            check: String::new(),
            ..self.clone()
        };
        serde_json::to_string(&bare).map_err(|_| VaultError::Storage)
    }

    fn check_binding<'a>(&'a self, bound: &'a str) -> Binding<'a> {
        Binding {
            vault_id: &self.vault_id,
            secret_id: "vault-state",
            kind: "vault-state",
            origin: bound,
        }
    }
}

/// Where sealed records and the state are kept. The metadata index is always on disk.
enum VaultFiles {
    Disk(PathBuf),
    /// The ephemeral backend: shared by every handle on the folder in this process.
    Memory(Arc<Mutex<BTreeMap<String, Vec<u8>>>>),
}

impl VaultFiles {
    fn memory(dir: &Path) -> Self {
        type Folders = Mutex<HashMap<PathBuf, Arc<Mutex<BTreeMap<String, Vec<u8>>>>>>;
        static FOLDERS: LazyLock<Folders> = LazyLock::new(Mutex::default);
        let mut folders = FOLDERS.lock().unwrap_or_else(|p| p.into_inner());
        Self::Memory(folders.entry(folder_key(dir)).or_default().clone())
    }

    fn read(&self, name: &str) -> Result<Option<Vec<u8>>, VaultError> {
        match self {
            Self::Disk(dir) => read_value(&dir.join(name)).map_err(|_| VaultError::Storage),
            Self::Memory(files) => Ok(lock(files).get(name).cloned()),
        }
    }

    fn write(&self, name: &str, bytes: &[u8]) -> Result<(), VaultError> {
        match self {
            Self::Disk(dir) => {
                write_verified(&dir.join(name), bytes).map_err(|_| VaultError::Storage)
            }
            Self::Memory(files) => {
                lock(files).insert(name.to_owned(), bytes.to_vec());
                Ok(())
            }
        }
    }

    fn remove(&self, name: &str) -> Result<(), VaultError> {
        match self {
            Self::Disk(dir) => remove_if_present(&dir.join(name)),
            Self::Memory(files) => {
                lock(files).remove(name);
                Ok(())
            }
        }
    }

    /// The names of the sealed records, without their suffix.
    fn records(&self) -> Result<Vec<String>, VaultError> {
        let names = match self {
            Self::Disk(dir) => folder_names(dir)?,
            Self::Memory(files) => lock(files).keys().cloned().collect(),
        };
        Ok(names
            .iter()
            .filter_map(|name| name.strip_suffix(RECORD_SUFFIX))
            .map(str::to_owned)
            .collect())
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|p| p.into_inner())
}

fn folder_key(dir: &Path) -> PathBuf {
    fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf())
}

pub(crate) fn folder_names(dir: &Path) -> Result<Vec<String>, VaultError> {
    let entries = fs::read_dir(dir).map_err(|_| VaultError::Storage)?;
    let mut names = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|_| VaultError::Storage)?;
        if let Ok(name) = entry.file_name().into_string() {
            names.push(name);
        }
    }
    Ok(names)
}

pub(crate) fn remove_if_present(path: &Path) -> Result<(), VaultError> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(_) => Err(VaultError::Storage),
    }
}

/// One folder's sealed records under one backend.
pub(crate) struct VaultCore {
    dir: PathBuf,
    files: VaultFiles,
    keys: Arc<VaultKeys>,
    process_lock: Arc<Mutex<()>>,
    /// A person can lock these records ([Self::set_locked]). Other records under the same key stay open.
    person_locks: bool,
}

/// Both locks of a folder, held for one operation.
pub(crate) struct Held<'a> {
    _process: MutexGuard<'a, ()>,
    /// Unlocked when it closes.
    _file: Option<fs::File>,
}

impl VaultCore {
    /// `dir` exists and is owner-only already ([crate::FileSecretStore::open]).
    pub(crate) fn new(dir: &Path, keys: Arc<VaultKeys>) -> Self {
        static LOCKS: LazyLock<Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>> =
            LazyLock::new(Mutex::default);
        let process_lock = lock(&LOCKS).entry(folder_key(dir)).or_default().clone();
        let files = if keys.kind() == VaultBackendKind::EphemeralMemoryOnly {
            VaultFiles::memory(dir)
        } else {
            VaultFiles::Disk(dir.to_path_buf())
        };
        Self {
            dir: dir.to_path_buf(),
            files,
            keys,
            process_lock,
            person_locks: false,
        }
    }

    pub(crate) fn locked_by_a_person(self) -> Self {
        Self {
            person_locks: true,
            ..self
        }
    }

    pub(crate) fn is_locked(&self) -> bool {
        self.person_locks && self.keys.person_lock.is_locked()
    }

    /// Only a vault with a passphrase can be locked, because nothing could open another one again.
    pub(crate) fn lock_status(&self) -> Option<VaultLockStatus> {
        let has_passphrase = self.kind() == VaultBackendKind::PassphraseKdf;
        let locked = self.is_locked();
        // Also locked when its state cannot be read.
        let locks = has_passphrase && (locked || self.read_state().ok()?.is_some());
        locks.then_some(VaultLockStatus { locked })
    }

    pub(crate) fn lock(&self) -> Result<(), VaultError> {
        let _held = self.hold()?;
        self.lock_status().ok_or(VaultError::Unavailable)?;
        self.keys.person_lock.lock();
        Ok(())
    }

    pub(crate) fn open_lock(&self, passphrase: HostSecret<String>) -> Result<(), VaultError> {
        let is_right = || self.verify_passphrase(passphrase);
        self.keys
            .person_lock
            .open(std::time::Instant::now, is_right)
    }

    pub(crate) fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn kind(&self) -> VaultBackendKind {
        self.keys.kind()
    }

    pub(crate) fn last_keychain_failure(&self) -> Option<crate::keyring::KeychainProbeFailure> {
        self.keys.last_failure()
    }

    fn is_ephemeral(&self) -> bool {
        matches!(self.files, VaultFiles::Memory(_))
    }

    pub(crate) fn hold(&self) -> Result<Held<'_>, VaultError> {
        let process = lock(&self.process_lock);
        let file = if self.is_ephemeral() {
            None
        } else {
            Some(lock_file(&self.dir.join(LOCK_FILE))?)
        };
        Ok(Held {
            _process: process,
            _file: file,
        })
    }

    pub(crate) fn read_state(&self) -> Result<Option<VaultState>, VaultError> {
        let Some(bytes) = self.files.read(STATE_FILE)? else {
            return Ok(None);
        };
        let state = (bytes.len() <= MAX_STATE_BYTES)
            .then(|| serde_json::from_slice::<VaultState>(&bytes).ok())
            .flatten()
            .filter(|state| {
                (Format::Value.schema()..=Format::Item.schema()).contains(&state.schema_version)
                    && state.backend == self.keys.kind()
                    && state.active.id_is_ours()
                    && state.retiring.as_ref().is_none_or(EpochKey::id_is_ours)
            });
        if state.is_none() {
            tracing::warn!("the secret vault's state is unreadable or from another backend");
        }
        state.map(Some).ok_or(VaultError::Unavailable)
    }

    /// Whether plaintext is waiting to be sealed or a key rotation to be finished.
    pub(crate) fn has_unfinished_work(&self) -> Result<bool, VaultError> {
        Ok(match self.read_state()? {
            Some(state) => {
                state.migration == MigrationState::InProgress || state.retiring.is_some()
            }
            None => {
                !migration::plaintext_names(&self.dir)?.is_empty()
                    || (self.is_ephemeral() && self.dir.join(STATE_FILE).exists())
            }
        })
    }

    /// Finishes what [Self::has_unfinished_work] found.
    pub(crate) fn finish_work(&self) -> Result<(), VaultError> {
        blocking(|| {
            let _held = self.hold()?;
            self.unlock(false).map(|_| ())
        })
    }

    /// The vault's keys, with any migration or rotation finished. `None` when there is no vault
    /// yet and `create` is false. Call with the locks held.
    fn unlock(&self, create: bool) -> Result<Option<Unlocked<'_>>, VaultError> {
        if self.is_locked() {
            return Err(VaultError::Locked);
        }
        let mut unlocked = match self.read_state()? {
            Some(state) => {
                let mut unlocked = Unlocked::existing(self, state)?;
                unlocked.items = unlocked.check_generation()?;
                unlocked
            }
            None => {
                let plaintext = !migration::plaintext_names(&self.dir)?.is_empty();
                if self.is_ephemeral() && (plaintext || self.dir.join(STATE_FILE).exists()) {
                    // Values that outlive this process never move under a key that does not.
                    tracing::warn!("stored secrets exist; the ephemeral backend refuses them");
                    return Err(VaultError::Unavailable);
                }
                if !self.files.records()?.is_empty() {
                    tracing::warn!("sealed secrets exist without the vault's state");
                    return Err(VaultError::Unavailable);
                }
                if !plaintext && !create {
                    return Ok(None);
                }
                Unlocked::new_vault(self, plaintext)?
            }
        };
        if unlocked.state.migration == MigrationState::InProgress
            || unlocked.state.retiring.is_some()
        {
            unlocked.begin_change()?;
        }
        if unlocked.state.migration == MigrationState::InProgress {
            migration::seal_plaintext(&mut unlocked)?;
        }
        if unlocked.state.retiring.is_some() {
            migration::finish_rotation(&mut unlocked)?;
        }
        Ok(Some(unlocked))
    }

    /// The vault, made when there is none yet, for changes under locks the caller holds.
    pub(crate) fn unlock_to_write(&self, _held: &Held<'_>) -> Result<Unlocked<'_>, VaultError> {
        let unlocked = self.unlock(true)?.ok_or(VaultError::Unavailable)?;
        unlocked.begin_change()?;
        Ok(unlocked)
    }

    /// Whether `candidate` is the passphrase the vault's key is sealed under. It is tried on the key file itself: a key in
    /// memory and the configured passphrase count for nothing, and no lock, failure or file changes.
    pub(crate) fn verify_passphrase(
        &self,
        candidate: HostSecret<String>,
    ) -> Result<bool, VaultError> {
        if self.kind() != VaultBackendKind::PassphraseKdf {
            return Err(VaultError::Unavailable);
        }
        let state = self.read_state()?.ok_or(VaultError::Unavailable)?;
        let slot = self.slot(&state.vault_id, state.active.epoch, &state.active.key_id);
        // The derivation takes a while on purpose.
        Ok(blocking(|| {
            WrappedKeyStore::passphrase(candidate).opens(slot)
        })?)
    }

    pub(crate) fn login_checks(&self) -> &super::LoginChecks {
        &self.keys.login_checks
    }

    /// The record's raw value; `None` when there is none. A typed item is refused.
    pub(crate) fn open_record(
        &self,
        record: &RecordRef,
    ) -> Result<Option<HostSecret<Vec<u8>>>, VaultError> {
        self.open_record_as(Format::Value, record)
    }

    pub(crate) fn open_record_as(
        &self,
        format: Format,
        record: &RecordRef,
    ) -> Result<Option<HostSecret<Vec<u8>>>, VaultError> {
        blocking(|| self.open_record_held(&self.hold()?, format, record))
    }

    /// [Self::open_record_as] for a caller that holds the Vault for more than this.
    pub(crate) fn open_record_held(
        &self,
        _held: &Held<'_>,
        format: Format,
        record: &RecordRef,
    ) -> Result<Option<HostSecret<Vec<u8>>>, VaultError> {
        let Some(unlocked) = self.unlock(false)? else {
            return Ok(None);
        };
        self.refuse_plaintext_beside(record)?;
        unlocked.open_sealed_record(format, record)
    }

    /// None when there is no Vault yet.
    pub(crate) fn unlock_to_read(
        &self,
        _held: &Held<'_>,
    ) -> Result<Option<Unlocked<'_>>, VaultError> {
        self.unlock(false)
    }

    pub(crate) fn open_item_held(
        &self,
        _held: &Held<'_>,
        record: &RecordRef,
    ) -> Result<VaultItem, VaultError> {
        let unlocked = self.unlock(false)?.ok_or(VaultError::NotFound)?;
        self.refuse_plaintext_beside(record)?;
        unlocked.open_item(record)
    }

    /// Whether the record says it is a typed item. Needs no key.
    pub(crate) fn is_item(&self, record: &RecordRef) -> Result<bool, VaultError> {
        Ok(self.format_of(record)? == Some(Format::Item))
    }

    /// What the record says it is. None when there is no record or it is damaged. Needs no key.
    pub(crate) fn format_of(&self, record: &RecordRef) -> Result<Option<Format>, VaultError> {
        let sealed = self.files.read(&sealed_name(&record.name))?;
        Ok(sealed.and_then(|sealed| Format::of(&sealed).ok()))
    }

    /// This record's 32 random bytes, made on first use. An older GOAT that ran here since the
    /// migration left a plaintext one of its own. That one is deleted unread, once
    /// `before_delete` has dealt with what it sealed; it gets the bytes that stay in use.
    pub(crate) fn random_record(
        &self,
        record: &RecordRef,
        before_delete: impl FnOnce(&[u8]) -> Result<(), VaultError>,
    ) -> Result<HostSecret<Vec<u8>>, VaultError> {
        blocking(|| {
            let _held = self.hold()?;
            let unlocked = self.unlock(true)?.ok_or(VaultError::Unavailable)?;
            let existing = unlocked.open_sealed_record(Format::Value, record)?;
            let value = match existing.filter(|value| !value.expose().is_empty()) {
                Some(value) => value,
                None => {
                    let key = VaultMasterKey::random().ok_or(VaultError::Unavailable)?;
                    unlocked.begin_change()?;
                    unlocked.seal_record(Format::Value, record, key.expose_master_key())?;
                    unlocked.commit_generation().inspect_err(|_| {
                        let _ = unlocked.drop_record(&record.name);
                    })?;
                    unlocked
                        .open_sealed_record(Format::Value, record)?
                        .ok_or(VaultError::Storage)?
                }
            };
            if migration::plaintext_path(&self.dir, &record.name).exists() {
                before_delete(value.expose())?;
                migration::remove_plaintext(&self.dir, &record.name)?;
                tracing::warn!(
                    record = record.name,
                    "an older version's plaintext key was deleted; it was not used"
                );
            }
            Ok(value)
        })
    }

    /// After the migration, a plaintext file under a record's name was put there by something
    /// else (an older GOAT, or someone replacing the value). It is never read.
    pub(crate) fn refuse_plaintext_beside(&self, record: &RecordRef) -> Result<(), VaultError> {
        if migration::plaintext_path(&self.dir, &record.name).exists() {
            tracing::warn!(
                record = record.name,
                "a plaintext secret file appeared beside the sealed vault; it is not used"
            );
            return Err(VaultError::Storage);
        }
        Ok(())
    }

    /// Removes the record in both forms. Needs no key, so revoking never depends on it.
    pub(crate) fn remove(&self, _held: &Held<'_>, record: &RecordRef) -> Result<(), VaultError> {
        migration::remove_plaintext(&self.dir, &record.name)?;
        self.files.remove(&sealed_name(&record.name))
    }

    /// Moves every record to a new master key and deletes the old one.
    pub(crate) fn rotate_master_key(&self) -> Result<(), VaultError> {
        blocking(|| {
            let _held = self.hold()?;
            // Before unlocking, which finishes an earlier rotation and so already changes records.
            migration::refuse_unlisted_values(&self.dir, &self.files.records()?)?;
            let Some(mut unlocked) = self.unlock(false)? else {
                return Ok(());
            };
            unlocked.begin_change()?;
            migration::start_rotation(&mut unlocked)?;
            migration::finish_rotation(&mut unlocked)
        })
    }
}

/// Opens the lock file, made this user's alone when missing and refused when it is not.
#[cfg(not(windows))]
fn open_lock_file(path: &Path) -> std::io::Result<fs::File> {
    goat2_engine_api::private_fs::open_private_append(path)
}

/// Opens the lock file, made this user's alone when missing and refused when it is not.
///
/// Windows locks only a handle that may read or write data, and an append handle may do neither
/// (LockFileEx answers ERROR_ACCESS_DENIED). So the file is opened again for reading, while a pin
/// keeps it from being renamed or deleted, and checked to be the pinned, still private file.
#[cfg(windows)]
fn open_lock_file(path: &Path) -> std::io::Result<fs::File> {
    use goat2_engine_api::owner_acl::{Kind, Pinned, Verdict};
    use std::os::windows::fs::OpenOptionsExt as _;
    /// FILE_FLAG_OPEN_REPARSE_POINT: never follow a link put in its place.
    const OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    drop(goat2_engine_api::private_fs::open_private_append(path)?);
    let pin = Pinned::open_readonly(path, Kind::File)?;
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(OPEN_REPARSE_POINT)
        .open(path)?;
    if pin.verdict()? != Verdict::Exact || !pin.same_file(&file)? {
        return Err(std::io::Error::other(
            "the lock file changed while it was being opened",
        ));
    }
    Ok(file)
}

/// Waits a bounded time for another process's operation to end.
fn lock_file(path: &Path) -> Result<fs::File, VaultError> {
    let file = open_lock_file(path).map_err(|err| {
        tracing::warn!(
            code = err.raw_os_error(),
            "the secret vault's lock file could not be opened"
        );
        VaultError::Storage
    })?;
    let start = Instant::now();
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(fs::TryLockError::WouldBlock) if start.elapsed() < LOCK_WAIT => {
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(fs::TryLockError::WouldBlock) => {
                tracing::warn!("the secret vault is locked by another process");
                return Err(VaultError::Unavailable);
            }
            Err(fs::TryLockError::Error(err)) => {
                tracing::warn!(
                    code = err.raw_os_error(),
                    "the system refused to lock the secret vault"
                );
                return Err(VaultError::Unavailable);
            }
        }
    }
}

fn sealed_name(name: &str) -> String {
    format!("{name}{RECORD_SUFFIX}")
}

/// A vault whose state was checked under its active key.
pub(crate) struct Unlocked<'a> {
    pub core: &'a VaultCore,
    pub state: VaultState,
    active: Arc<VaultMasterKey>,
    retiring: Option<Arc<VaultMasterKey>>,
    /// The typed items and their rules, by the generation file.
    items: Vec<ItemMark>,
}

impl<'a> Unlocked<'a> {
    fn existing(core: &'a VaultCore, state: VaultState) -> Result<Self, VaultError> {
        let load = |key: &EpochKey| {
            let slot = core.slot(&state.vault_id, key.epoch, &key.key_id);
            core.keys.load(slot, key.keychain_tier)
        };
        let Some(active) = load(&state.active)? else {
            tracing::warn!("the secret vault's key is missing; it is not replaced");
            return Err(VaultError::Unavailable);
        };
        let sealed = base64::engine::general_purpose::STANDARD
            .decode(&state.check)
            .map_err(|_| VaultError::Unavailable)?;
        let bound = state.bound_text()?;
        let checked = envelope::epoch_of(&sealed) == Ok(state.active.epoch)
            && envelope::open(&active, &state.check_binding(&bound), &sealed).is_ok();
        if !checked {
            tracing::warn!("the secret vault's state does not match its key");
            return Err(VaultError::Unavailable);
        }
        let retiring = match &state.retiring {
            Some(key) => load(key)?,
            None => None,
        };
        Ok(Self {
            core,
            state,
            active,
            retiring,
            items: Vec::new(),
        })
    }

    fn new_vault(core: &'a VaultCore, plaintext: bool) -> Result<Self, VaultError> {
        let (vault_id, key_id) = (new_id(), new_id());
        let (active, keychain_tier) = core.make_key(&vault_id, 1, &key_id)?;
        migration::crash_point("key-stored")?;
        let mut unlocked = Self {
            core,
            state: VaultState {
                schema_version: Format::Value.schema(),
                vault_id,
                backend: core.keys.kind(),
                active: EpochKey {
                    epoch: 1,
                    key_id,
                    keychain_tier,
                },
                retiring: None,
                migration: if plaintext {
                    MigrationState::InProgress
                } else {
                    MigrationState::Complete
                },
                check: String::new(),
            },
            active,
            retiring: None,
            items: Vec::new(),
        };
        unlocked.write_state()?;
        migration::crash_point("state-created")?;
        unlocked.unstage_named_keys()?;
        unlocked.commit_generation()?;
        Ok(unlocked)
    }

    pub(crate) fn write_state(&mut self) -> Result<(), VaultError> {
        let bound = self.state.bound_text()?;
        let sealed = envelope::seal(
            &self.active,
            self.state.active.epoch,
            &self.state.check_binding(&bound),
            b"",
        )
        .map_err(|_| VaultError::Storage)?;
        self.state.check = base64::engine::general_purpose::STANDARD.encode(sealed);
        let bytes = serde_json::to_vec_pretty(&self.state).map_err(|_| VaultError::Storage)?;
        self.core.files.write(STATE_FILE, &bytes)
    }

    fn key(&self, epoch: u64) -> Result<&VaultMasterKey, VaultError> {
        if epoch == self.state.active.epoch {
            return Ok(&self.active);
        }
        match (&self.state.retiring, &self.retiring) {
            (Some(named), Some(key)) if named.epoch == epoch => Ok(key),
            _ => Err(VaultError::Storage),
        }
    }

    /// An item seals its own name and site, so it is not bound to what the list says about them: a crash between the
    /// record and the list never makes it unreadable, and an edited list never moves it to another site.
    pub(super) fn binding<'b>(&'b self, format: Format, record: &'b RecordRef) -> Binding<'b> {
        let (kind, origin) = match format {
            Format::Value => (record.kind.as_str(), record.origin.as_str()),
            Format::Item => ("vault-item", ""),
        };
        Binding {
            vault_id: &self.state.vault_id,
            secret_id: &record.secret_id,
            kind,
            origin,
        }
    }

    /// Call before the first item is sealed, once nothing else can refuse the change.
    pub(crate) fn allow_items(&mut self) -> Result<(), VaultError> {
        if self.state.schema_version == Format::Item.schema() {
            return Ok(());
        }
        self.state.schema_version = Format::Item.schema();
        self.write_state()?;
        migration::crash_point("items-allowed")
    }

    /// Seals under the active key and opens the result again before it replaces anything.
    pub(crate) fn seal_record(
        &self,
        format: Format,
        record: &RecordRef,
        plain: &[u8],
    ) -> Result<(), VaultError> {
        let binding = self.binding(format, record);
        let epoch = self.state.active.epoch;
        let sealed = envelope::seal_as(format, &self.active, epoch, &binding, plain)
            .map_err(|_| VaultError::Storage)?;
        let opens = envelope::open_as(format, &self.active, &binding, &sealed)
            .is_ok_and(|value| value.expose().as_slice() == plain);
        if !opens {
            return Err(VaultError::Storage);
        }
        self.core.files.write(&sealed_name(&record.name), &sealed)
    }

    /// Replaces the record together with what `then` writes about it, and counts the change: when a
    /// later step fails, `undo` takes back what `then` began and the previous sealed bytes go back.
    /// They were read after any rotation ended, so a key for them stays. A plaintext file under the
    /// same name goes: the value the person just set wins.
    pub(crate) fn replace_record(
        &self,
        format: Format,
        record: &RecordRef,
        plain: &[u8],
        then: impl FnOnce() -> Result<(), VaultError>,
        undo: impl FnOnce(),
    ) -> Result<(), VaultError> {
        let previous = self.sealed_bytes(&record.name)?;
        let rule = match format {
            Format::Value => None,
            Format::Item => {
                let item: VaultItem =
                    serde_json::from_slice(plain).map_err(|_| VaultError::Storage)?;
                Some((record.name.as_str(), strictness(item.access.as_ref())))
            }
        };
        let mut described = false;
        let result = self
            .seal_record(format, record, plain)
            .and_then(|()| migration::remove_plaintext(&self.core.dir, &record.name))
            .and_then(|()| migration::crash_point("value-replaced"))
            .and_then(|()| {
                described = true;
                then()
            })
            .and_then(|()| self.commit_change(rule));
        if result.is_err() {
            // The new generation already says that the raw value is an item now, so the raw one would never open again and
            // the item stays. The caller still gets the error: until a next try moves the counter, both older files together
            // would pass.
            let was_raw = previous
                .as_deref()
                .is_some_and(|sealed| Format::of(sealed) == Ok(Format::Value));
            if format == Format::Item && was_raw && self.is_marked(&record.name) {
                return result;
            }
            if described {
                undo();
            }
            let undone = match &previous {
                Some(sealed) => self.core.files.write(&sealed_name(&record.name), sealed),
                None => self.drop_record(&record.name),
            };
            if undone.is_err() {
                tracing::warn!("a secret's previous value could not be put back");
            }
        }
        result
    }

    pub(crate) fn sealed_bytes(&self, name: &str) -> Result<Option<Vec<u8>>, VaultError> {
        self.core.files.read(&sealed_name(name))
    }

    pub(crate) fn open_sealed_record(
        &self,
        format: Format,
        record: &RecordRef,
    ) -> Result<Option<HostSecret<Vec<u8>>>, VaultError> {
        // A raw value has no rule. Only somebody who put an older copy back can make one of an item again.
        if format == Format::Value && self.rule_mark(&record.name).is_some() {
            tracing::warn!(
                record = record.name,
                "an older copy of a Vault item is refused"
            );
            return Err(VaultError::Storage);
        }
        self.sealed_bytes(&record.name)?
            .map(|sealed| self.open_sealed_bytes(format, record, &sealed))
            .transpose()
    }

    pub(crate) fn open_sealed_bytes(
        &self,
        format: Format,
        record: &RecordRef,
        sealed: &[u8],
    ) -> Result<HostSecret<Vec<u8>>, VaultError> {
        let epoch = envelope::epoch_of(sealed).map_err(|_| VaultError::Storage)?;
        let binding = self.binding(format, record);
        envelope::open_as(format, self.key(epoch)?, &binding, sealed).map_err(|_| {
            tracing::warn!(record = record.name, "a sealed secret does not open");
            VaultError::Storage
        })
    }

    pub(crate) fn record_epoch(&self, name: &str) -> Result<Option<u64>, VaultError> {
        let sealed = self.sealed_bytes(name)?;
        Ok(sealed.and_then(|sealed| envelope::epoch_of(&sealed).ok()))
    }

    pub(crate) fn record_names(&self) -> Result<Vec<String>, VaultError> {
        self.core.files.records()
    }

    pub(crate) fn drop_record(&self, name: &str) -> Result<(), VaultError> {
        self.core.files.remove(&sealed_name(name))
    }

    /// Makes a new key active and the current one retiring, once the state names both.
    pub(crate) fn activate_next_key(&mut self) -> Result<(), VaultError> {
        let epoch = self
            .state
            .active
            .epoch
            .checked_add(1)
            .ok_or(VaultError::Storage)?;
        let key_id = new_id();
        let (key, keychain_tier) = self.core.make_key(&self.state.vault_id, epoch, &key_id)?;
        migration::crash_point("next-key-stored")?;
        let old = std::mem::replace(&mut self.active, key);
        self.retiring = Some(old);
        let next = EpochKey {
            epoch,
            key_id,
            keychain_tier,
        };
        self.state.retiring = Some(std::mem::replace(&mut self.state.active, next));
        self.write_state()?;
        migration::crash_point("next-key-active")?;
        self.unstage_named_keys()?;
        // Counted here too: a rotation that has to keep the old key ends without another commit.
        self.commit_generation()
    }

    /// Forgets the retiring key: first in the state, then where it is kept. Nothing is sealed under
    /// it any more, except the generation, which the commit seals again.
    pub(crate) fn drop_retiring_key(&mut self) -> Result<(), VaultError> {
        let Some(old) = self.state.retiring.clone() else {
            return Ok(());
        };
        self.commit_generation()?;
        self.core.stage_key(StagedKey {
            vault_id: self.state.vault_id.clone(),
            epoch: old.epoch,
            key_id: old.key_id.clone(),
            keychain_tier: old.keychain_tier,
        })?;
        self.state.retiring = None;
        self.write_state()?;
        self.retiring = None;
        migration::crash_point("old-key-unnamed")?;
        // While the old key exists, an older copy could still be opened with it, so its counter stays too.
        if self.delete_unnamed_keys() {
            self.drop_counter_beside(&old);
        }
        Ok(())
    }
}

impl VaultCore {
    /// A new key, on the staging list until a durable state names it.
    fn make_key(
        &self,
        vault_id: &str,
        epoch: u64,
        key_id: &str,
    ) -> Result<(Arc<VaultMasterKey>, Option<KeychainTier>), VaultError> {
        self.stage_key(StagedKey {
            vault_id: vault_id.to_owned(),
            epoch,
            key_id: key_id.to_owned(),
            keychain_tier: None,
        })?;
        Ok(self.keys.create(self.slot(vault_id, epoch, key_id))?)
    }

    fn slot<'s>(&'s self, vault_id: &'s str, epoch: u64, key_id: &'s str) -> KeySlot<'s> {
        KeySlot {
            dir: &self.dir,
            vault_id,
            epoch,
            key_id,
        }
    }
}

/// Plaintext bytes read for the migration, wiped after it.
pub(crate) type Plaintext = Zeroizing<Vec<u8>>;
