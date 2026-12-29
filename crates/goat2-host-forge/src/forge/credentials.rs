//! Private credential snapshots for forge reads. This store must have its own directory, separate
//! from SecretRequests. FileSecretStore's atomic rename is the durability boundary here.

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex, OnceLock, Weak},
};

use async_trait::async_trait;
use goat2_contracts::SecretReference;
use hmac::{Hmac, Mac};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::Sha256;

use super::{State, invalidate_credential_state};
use crate::secrets::{self, FileSecretStore, ReferenceReader, SecretStore, SecretValue};

/// Fixed, value-free failures for acquisition and storage.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CredentialError {
    #[error("invalid forge credential configuration")]
    Invalid,
    #[error("forge credential unavailable")]
    Unavailable,
    #[error("forge credential changed")]
    Changed,
    #[error("forge credential storage failed")]
    Storage,
}

/// Stable random identifier. Its file name contains no credential value or account name.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct CredentialId(String);

impl CredentialId {
    pub fn parse(value: &str) -> Result<Self, CredentialError> {
        let id = uuid::Uuid::parse_str(value).map_err(|_| CredentialError::Invalid)?;
        if id.get_version_num() != 4 || id.to_string() != value {
            return Err(CredentialError::Invalid);
        }
        Ok(Self(value.to_owned()))
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
    fn name(&self) -> String {
        format!("credential-{}", self.0)
    }
}

/// A configured value or a vault reference. Debug never prints either.
#[derive(Clone)]
pub enum CredentialMaterial {
    Value(SecretValue),
    Reference(SecretReference),
}
impl std::fmt::Debug for CredentialMaterial {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("CredentialMaterial(<redacted>)")
    }
}

/// Metadata supplied by a trusted adapter. A configured record can omit the account because its
/// permanent id still isolates it; external sources must establish an account before reuse.
#[derive(Clone, Debug)]
pub struct CredentialMetadata {
    pub provider: String,
    pub origin: String,
    pub account: Option<String>,
    pub secret_kind: Option<SecretKind>,
}

/// Bitbucket's two distinct authentication schemes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SecretKind {
    AccessToken,
    ApiToken,
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct Fingerprint([u8; 32]);
impl std::fmt::Debug for Fingerprint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("<opaque>")
    }
}
fn fingerprint(value: &SecretValue) -> Fingerprint {
    static KEY: OnceLock<[u8; 64]> = OnceLock::new();
    let key = KEY.get_or_init(|| {
        let mut key = [0; 64];
        rand::rng().fill_bytes(&mut key[..32]);
        key
    });
    let mut mac = Hmac::<Sha256>::new(&(*key).into());
    mac.update(value.expose().as_bytes());
    Fingerprint(mac.finalize().into_bytes().into())
}

/// All fields participate in equality and hashing; fingerprints are keyed per process and never
/// expose raw values. Configured identities also carry the permanent id and generation.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct CredentialIdentity {
    provider: String,
    origin: String,
    account: Option<String>,
    secret_kind: Option<SecretKind>,
    fingerprint: Fingerprint,
    configured: Option<(CredentialId, u64)>,
    helper_fingerprint: Option<String>,
}
impl std::fmt::Debug for CredentialIdentity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CredentialIdentity")
            .field("provider", &self.provider)
            .field("origin", &self.origin)
            .field("account", &self.account.as_ref().map(|_| "<redacted>"))
            .field("secret_kind", &self.secret_kind)
            .field("source_fingerprint", &self.fingerprint)
            .field("configured", &self.configured)
            .finish()
    }
}
impl CredentialIdentity {
    /// Opaque, process-scoped key for a watch fingerprint; no credential or account is persisted.
    pub(crate) fn watch_scope_key(&self) -> String {
        use sha2::Digest;
        let mut hasher = Sha256::new();
        let hash_str = |h: &mut Sha256, value: &str| {
            h.update((value.len() as u64).to_be_bytes());
            h.update(value.as_bytes());
        };
        let hash_opt_str = |h: &mut Sha256, value: Option<&str>| match value {
            Some(v) => {
                h.update([1u8]);
                hash_str(h, v);
            }
            None => h.update([0u8]),
        };
        hash_str(&mut hasher, self.provider.as_str());
        hash_str(&mut hasher, self.origin.as_str());
        hash_opt_str(&mut hasher, self.account.as_deref());
        hash_str(&mut hasher, &self.source_fingerprint());
        match &self.configured {
            Some((id, generation)) => {
                hasher.update([1u8]);
                hash_str(&mut hasher, id.as_str());
                hasher.update(generation.to_be_bytes());
            }
            None => hasher.update([0u8]),
        }
        hasher.update([match self.secret_kind {
            None => 0u8,
            Some(SecretKind::AccessToken) => 1u8,
            Some(SecretKind::ApiToken) => 2u8,
        }]);
        format!("{:x}", hasher.finalize())
    }
    pub fn provider(&self) -> &str {
        &self.provider
    }
    pub fn origin(&self) -> &str {
        &self.origin
    }
    pub fn account(&self) -> Option<&str> {
        self.account.as_deref()
    }
    pub fn configured(&self) -> Option<(&CredentialId, u64)> {
        self.configured
            .as_ref()
            .map(|(id, generation)| (id, *generation))
    }
    pub fn secret_kind(&self) -> Option<SecretKind> {
        self.secret_kind
    }
    pub fn is_gitlab_cli(&self) -> bool {
        self.helper_fingerprint.is_some()
    }
    /// Opaque per-process keyed fingerprint for scoping downstream provider state.
    pub fn source_fingerprint(&self) -> String {
        if let Some(fingerprint) = &self.helper_fingerprint {
            return fingerprint.clone();
        }
        self.fingerprint
            .0
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }
}

/// One value and the identity computed from that same value. Only the dispatch boundary can
/// access the value; Debug is value-free.
#[derive(Clone)]
pub struct CredentialSnapshot {
    identity: CredentialIdentity,
    value: Option<SecretValue>,
    fence: Option<ConfiguredFence>,
}
impl std::fmt::Debug for CredentialSnapshot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CredentialSnapshot")
            .field("identity", &self.identity)
            .field("value", &"<redacted>")
            .finish()
    }
}
impl CredentialSnapshot {
    /// For a trusted CLI/environment adapter after it has established the account for this value.
    pub fn external(
        metadata: CredentialMetadata,
        value: SecretValue,
    ) -> Result<Self, CredentialError> {
        let metadata = checked_metadata(metadata, true)?;
        Self::make(metadata, value, None)
    }
    fn make(
        metadata: CredentialMetadata,
        value: SecretValue,
        fence: Option<ConfiguredFence>,
    ) -> Result<Self, CredentialError> {
        if value.expose().is_empty() {
            return Err(CredentialError::Invalid);
        }
        let configured = fence.as_ref().map(|f| (f.id.clone(), f.generation));
        Ok(Self {
            identity: CredentialIdentity {
                provider: metadata.provider,
                origin: metadata.origin,
                account: metadata.account,
                secret_kind: metadata.secret_kind,
                fingerprint: fingerprint(&value),
                configured,
                helper_fingerprint: None,
            },
            value: Some(value),
            fence,
        })
    }
    pub(super) fn gitlab_cli(
        metadata: CredentialMetadata,
        opaque: String,
    ) -> Result<Self, CredentialError> {
        let metadata = checked_metadata(metadata, true)?;
        if metadata.provider != "gitlab"
            || !metadata.origin.starts_with("https://")
            || opaque.len() != 73
            || !opaque.starts_with("glab-cli:")
            || !opaque[9..]
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err(CredentialError::Invalid);
        }
        let keyed = fingerprint(&SecretValue::new(opaque.clone()));
        Ok(Self {
            identity: CredentialIdentity {
                provider: metadata.provider,
                origin: metadata.origin,
                account: metadata.account,
                secret_kind: None,
                fingerprint: keyed,
                configured: None,
                helper_fingerprint: Some(opaque),
            },
            value: None,
            fence: None,
        })
    }
    pub fn identity(&self) -> &CredentialIdentity {
        &self.identity
    }
    pub(super) fn value(&self) -> Option<&SecretValue> {
        self.value.as_ref()
    }
    /// Hold the record lock across a synchronous cache/dispatch/commit decision. The callback must
    /// not await or re-enter the credential store. Mutation takes the same lock before invalidation.
    pub(super) fn if_current<T>(
        &self,
        state: &Arc<Mutex<State>>,
        action: impl FnOnce() -> T,
    ) -> Result<T, CredentialError> {
        self.dispatch_if_current(|| {
            if let Some(fence) = &self.fence {
                fence.store.subscribe(state);
            }
            action()
        })
    }

    /// Fence synchronous dispatch without subscribing a one-shot operation to cache updates.
    pub(super) fn dispatch_if_current<T>(
        &self,
        action: impl FnOnce() -> T,
    ) -> Result<T, CredentialError> {
        if let Some(fence) = &self.fence {
            let lock = fence.store.store.consume_lock();
            let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
            let record = fence
                .store
                .load(&fence.id)?
                .ok_or(CredentialError::Changed)?;
            if record.generation != fence.generation
                || record.material.is_none()
                || record.id != fence.id
                || record.provider != self.identity.provider
                || record.origin != self.identity.origin
                || record.account != self.identity.account
                || record.secret_kind != self.identity.secret_kind
            {
                return Err(CredentialError::Changed);
            }
            Ok(action())
        } else {
            Ok(action())
        }
    }
}

/// Every call obtains a fresh snapshot. In particular a CLI/environment implementation must reread
/// its source and bind the returned value to its account; it must fail closed when it cannot do so.
#[async_trait]
pub trait CredentialSource: Send + Sync {
    async fn snapshot(&self) -> Result<CredentialSnapshot, CredentialError>;
}

#[derive(Clone)]
struct ConfiguredFence {
    store: Arc<CredentialStore>,
    id: CredentialId,
    generation: u64,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    version: u8,
    id: CredentialId,
    generation: u64,
    provider: String,
    origin: String,
    account: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    secret_kind: Option<SecretKind>,
    material: Option<StoredMaterial>,
    /// GitHub App sign-in state (forge/github_app.rs). Present on every record the App sign-in owns,
    /// tombstones included, so the next sign-in reuses the record; the plain rotate() clears it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    app: Option<AppSession>,
}
#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
enum StoredMaterial {
    Value(String),
    Reference(SecretReference),
}

/// The refresh side of a GitHub App user session. Times are Unix milliseconds. The refresh token is
/// only ever stored sealed (AES-256-GCM, key outside this directory; forge/github_app.rs).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct AppSession {
    pub(super) client_id: String,
    pub(super) host: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) access_expires_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) refresh_expires_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) refresh: Option<SealedValue>,
}
impl std::fmt::Debug for AppSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AppSession")
            .field("host", &self.host)
            .field("access_expires_at", &self.access_expires_at)
            .field("refresh_expires_at", &self.refresh_expires_at)
            .field("refresh", &self.refresh.as_ref().map(|_| "<sealed>"))
            .finish()
    }
}

/// Hex nonce and ciphertext (tag appended). Opaque to this module.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct SealedValue {
    pub(super) nonce: String,
    pub(super) ciphertext: String,
}

/// Metadata of one record as the App sign-in sees it. Never carries a value.
#[derive(Clone, Debug)]
pub(super) struct AppRecordView {
    pub(super) id: CredentialId,
    pub(super) generation: u64,
    pub(super) origin: String,
    pub(super) account: Option<String>,
    pub(super) active: bool,
    pub(super) app: Option<AppSession>,
}

/// What a sign-in expects to find for its origin when it commits.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum AppExpect {
    /// No App record for the origin.
    Absent,
    /// This App record, at this generation (active or tombstone).
    Record(CredentialId, u64),
}

/// Every store reader requires the folder's GitHub App gate for App records. Missing gates,
/// expired tokens and sessions outside the current config fail closed.
pub(super) trait AppGate: Send + Sync {
    fn admit(&self, app: &AppSession) -> bool;
}

/// A signed-out App record keeps its marker (client id, host) and drops everything else.
fn clear_app_session(record: &mut Record) {
    if let Some(app) = record.app.as_mut() {
        app.access_expires_at = None;
        app.refresh_expires_at = None;
        app.refresh = None;
    }
}

#[derive(Default)]
struct Coordinator {
    subscribers: Mutex<Vec<Weak<Mutex<State>>>>,
    app_gate: Mutex<Option<Weak<dyn AppGate>>>,
}
fn coordinator(path: PathBuf) -> Arc<Coordinator> {
    static COORDINATORS: OnceLock<Mutex<HashMap<PathBuf, Weak<Coordinator>>>> = OnceLock::new();
    let mut all = COORDINATORS
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if let Some(existing) = all.get(&path).and_then(Weak::upgrade) {
        return existing;
    }
    all.retain(|_, value| value.strong_count() > 0);
    let created = Arc::new(Coordinator::default());
    all.insert(path, Arc::downgrade(&created));
    created
}

/// File-backed credential records; pass a dedicated caller-owned directory such as
/// `<dataDir>/forge-credentials`, never the SecretRequests directory. All instances opened on
/// the same directory share the FileSecretStore lock and in-process invalidations.
pub struct CredentialStore {
    store: FileSecretStore,
    coordinator: Arc<Coordinator>,
}
impl CredentialStore {
    pub fn open(directory: impl Into<PathBuf>) -> Result<Arc<Self>, CredentialError> {
        let store = FileSecretStore::open(directory).map_err(|_| CredentialError::Storage)?;
        let path = std::fs::canonicalize(store.directory().ok_or(CredentialError::Storage)?)
            .map_err(|_| CredentialError::Storage)?;
        Ok(Arc::new(Self {
            store,
            coordinator: coordinator(path),
        }))
    }
    fn subscribe(&self, state: &Arc<Mutex<State>>) {
        let mut subscribers = self
            .coordinator
            .subscribers
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        subscribers.retain(|s| s.strong_count() > 0);
        if !subscribers.iter().any(|s| s.ptr_eq(&Arc::downgrade(state))) {
            subscribers.push(Arc::downgrade(state));
        }
    }
    pub(super) fn set_app_gate(&self, gate: Weak<dyn AppGate>) {
        *self
            .coordinator
            .app_gate
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(gate);
    }
    fn app_admitted(&self, origin: &str, app: &AppSession) -> bool {
        let gate = self
            .coordinator
            .app_gate
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .and_then(Weak::upgrade);
        origin == format!("https://{}", app.host) && gate.is_some_and(|gate| gate.admit(app))
    }
    fn invalidate(&self, id: &CredentialId) {
        let mut subscribers = self
            .coordinator
            .subscribers
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        subscribers.retain(|subscriber| {
            if let Some(state) = subscriber.upgrade() {
                invalidate_credential_state(&state, id);
                true
            } else {
                false
            }
        });
    }
    fn load(&self, id: &CredentialId) -> Result<Option<Record>, CredentialError> {
        let bytes = self
            .store
            .get(&id.name())
            .map_err(|_| CredentialError::Storage)?;
        bytes
            .map(|b| {
                let record: Record =
                    serde_json::from_slice(&b).map_err(|_| CredentialError::Storage)?;
                if record.version != 1 || record.generation == 0 || record.id != *id {
                    return Err(CredentialError::Storage);
                }
                Ok(record)
            })
            .transpose()
    }
    fn write(&self, record: &Record, create: bool) -> Result<(), CredentialError> {
        let bytes = serde_json::to_vec(record).map_err(|_| CredentialError::Storage)?;
        if create {
            self.store.create(&record.id.name(), &bytes)
        } else {
            self.store.set(&record.id.name(), &bytes)
        }
        .map_err(|_| CredentialError::Storage)
    }
    /// Create a permanent random record. A caller persists only the returned id, not the value.
    pub fn create(
        &self,
        metadata: CredentialMetadata,
        material: CredentialMaterial,
    ) -> Result<CredentialId, CredentialError> {
        let metadata = checked_metadata(metadata, false)?;
        let material = checked_material(material)?;
        let lock = self.store.consume_lock();
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        let id = CredentialId(uuid::Uuid::new_v4().to_string());
        let record = Record {
            version: 1,
            id: id.clone(),
            generation: 1,
            provider: metadata.provider,
            origin: metadata.origin,
            account: metadata.account,
            secret_kind: metadata.secret_kind,
            material: Some(material),
            app: None,
        };
        self.write(&record, true)?;
        Ok(id)
    }
    /// Rotate or reconnect a tombstone; identity is permanent and generation strictly advances.
    pub fn rotate(
        &self,
        id: &CredentialId,
        metadata: CredentialMetadata,
        material: CredentialMaterial,
    ) -> Result<u64, CredentialError> {
        let metadata = checked_metadata(metadata, false)?;
        let material = checked_material(material)?;
        let lock = self.store.consume_lock();
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut record = self.load(id)?.ok_or(CredentialError::Unavailable)?;
        record.generation = record
            .generation
            .checked_add(1)
            .ok_or(CredentialError::Storage)?;
        record.provider = metadata.provider;
        record.origin = metadata.origin;
        record.account = metadata.account;
        record.secret_kind = metadata.secret_kind;
        record.material = Some(material);
        record.app = None;
        self.write(&record, false)?;
        self.invalidate(id);
        Ok(record.generation)
    }
    /// Publish a tombstone, even on repeated disconnect, retaining id and advancing generation.
    pub fn disconnect(&self, id: &CredentialId) -> Result<u64, CredentialError> {
        let lock = self.store.consume_lock();
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut record = self.load(id)?.ok_or(CredentialError::Unavailable)?;
        record.generation = record
            .generation
            .checked_add(1)
            .ok_or(CredentialError::Storage)?;
        record.material = None;
        clear_app_session(&mut record);
        self.write(&record, false)?;
        self.invalidate(id);
        Ok(record.generation)
    }
    /// Every record's metadata (sorted by file name), for the App sign-in's status, conflict check
    /// and orphan sweep. Unreadable records are skipped, as in find_for_origin.
    pub(super) fn app_records(&self) -> Result<Vec<AppRecordView>, CredentialError> {
        let lock = self.store.consume_lock();
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        self.app_records_locked()
    }
    fn app_records_locked(&self) -> Result<Vec<AppRecordView>, CredentialError> {
        let mut names = self.store.names().map_err(|_| CredentialError::Storage)?;
        names.sort();
        let mut out = Vec::new();
        for name in names {
            let Some(uuid) = name.strip_prefix("credential-") else {
                continue;
            };
            let Ok(id) = CredentialId::parse(uuid) else {
                continue;
            };
            if let Ok(Some(record)) = self.load(&id) {
                out.push(AppRecordView {
                    id,
                    generation: record.generation,
                    origin: record.origin,
                    account: record.account,
                    active: record.material.is_some(),
                    app: record.app,
                });
            }
        }
        Ok(out)
    }
    /// Commit a GitHub App sign-in under the store lock. Refuses with Changed unless the origin's
    /// App record is still what `expected` says and no other active credential exists for the
    /// origin. `seal` gets the record id and the generation being written (its AAD).
    pub(super) fn store_app_session(
        &self,
        expected: &AppExpect,
        metadata: CredentialMetadata,
        access: SecretValue,
        seal: impl FnOnce(&CredentialId, u64) -> Result<AppSession, CredentialError>,
    ) -> Result<(CredentialId, u64), CredentialError> {
        let metadata = checked_metadata(metadata, true)?;
        let material = checked_material(CredentialMaterial::Value(access))?;
        let lock = self.store.consume_lock();
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        let same_origin: Vec<AppRecordView> = self
            .app_records_locked()?
            .into_iter()
            .filter(|r| r.origin == metadata.origin)
            .collect();
        if same_origin.iter().any(|r| r.active && r.app.is_none()) {
            return Err(CredentialError::Changed);
        }
        let app_records: Vec<&AppRecordView> =
            same_origin.iter().filter(|r| r.app.is_some()).collect();
        match expected {
            AppExpect::Absent => {
                if !app_records.is_empty() {
                    return Err(CredentialError::Changed);
                }
                let id = CredentialId(uuid::Uuid::new_v4().to_string());
                let app = seal(&id, 1)?;
                let record = Record {
                    version: 1,
                    id: id.clone(),
                    generation: 1,
                    provider: metadata.provider,
                    origin: metadata.origin,
                    account: metadata.account,
                    secret_kind: metadata.secret_kind,
                    material: Some(material),
                    app: Some(app),
                };
                self.write(&record, true)?;
                Ok((id, 1))
            }
            AppExpect::Record(id, generation) => {
                if app_records.len() != 1 || app_records[0].id != *id {
                    return Err(CredentialError::Changed);
                }
                let mut record = self.load(id)?.ok_or(CredentialError::Changed)?;
                if record.generation != *generation || record.app.is_none() {
                    return Err(CredentialError::Changed);
                }
                let next = record
                    .generation
                    .checked_add(1)
                    .ok_or(CredentialError::Storage)?;
                let app = seal(id, next)?;
                record.generation = next;
                record.provider = metadata.provider;
                record.origin = metadata.origin;
                record.account = metadata.account;
                record.secret_kind = metadata.secret_kind;
                record.material = Some(material);
                record.app = Some(app);
                self.write(&record, false)?;
                self.invalidate(id);
                Ok((id.clone(), next))
            }
        }
    }
    /// Replace a refreshed App session only while the record is still the active App record at
    /// `expected_generation` (a sign-out or a newer sign-in during the refresh wins).
    pub(super) fn rotate_app_session(
        &self,
        id: &CredentialId,
        expected_generation: u64,
        access: SecretValue,
        seal: impl FnOnce(&CredentialId, u64) -> Result<AppSession, CredentialError>,
    ) -> Result<u64, CredentialError> {
        let material = checked_material(CredentialMaterial::Value(access))?;
        let lock = self.store.consume_lock();
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut record = self.load(id)?.ok_or(CredentialError::Changed)?;
        if record.generation != expected_generation
            || record.material.is_none()
            || record.app.is_none()
        {
            return Err(CredentialError::Changed);
        }
        let next = record
            .generation
            .checked_add(1)
            .ok_or(CredentialError::Storage)?;
        let app = seal(id, next)?;
        record.generation = next;
        record.material = Some(material);
        record.app = Some(app);
        self.write(&record, false)?;
        self.invalidate(id);
        Ok(next)
    }
    /// Sign out an App record only if it is still at `expected_generation`. Returns whether the
    /// record is signed out afterwards because of this call or already was.
    pub(super) fn disconnect_if_generation(
        &self,
        id: &CredentialId,
        expected_generation: u64,
    ) -> Result<bool, CredentialError> {
        let lock = self.store.consume_lock();
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        let Some(mut record) = self.load(id)? else {
            return Ok(false);
        };
        if record.generation != expected_generation || record.app.is_none() {
            return Ok(false);
        }
        if record.material.is_none() {
            return Ok(true);
        }
        record.generation = record
            .generation
            .checked_add(1)
            .ok_or(CredentialError::Storage)?;
        record.material = None;
        clear_app_session(&mut record);
        self.write(&record, false)?;
        self.invalidate(id);
        Ok(true)
    }
    pub fn source(
        self: &Arc<Self>,
        id: CredentialId,
        reader: Option<Arc<dyn ReferenceReader>>,
    ) -> ConfiguredCredentialSource {
        ConfiguredCredentialSource {
            store: self.clone(),
            id,
            reader,
        }
    }
    /// Whether a configured credential is GOAT's GitHub App sign-in (diagnostics; nothing secret
    /// leaves the store).
    pub fn is_app_sign_in(&self, id: &CredentialId) -> bool {
        self.load(id)
            .ok()
            .flatten()
            .is_some_and(|record| record.app.is_some())
    }
    /// Find the first active (non-tombstone) credential id whose normalized origin matches
    /// `origin`. Returns metadata only — never secret material.
    pub fn find_for_origin(&self, origin: &str) -> Result<Option<CredentialId>, CredentialError> {
        let normalized = url::Url::parse(origin)
            .map_err(|_| CredentialError::Invalid)?
            .origin()
            .ascii_serialization();
        let lock = self.store.consume_lock();
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut names = self.store.names().map_err(|_| CredentialError::Storage)?;
        names.sort();
        for name in names {
            let Some(uuid) = name.strip_prefix("credential-") else {
                continue;
            };
            let Ok(id) = CredentialId::parse(uuid) else {
                continue;
            };
            if let Ok(Some(record)) = self.load(&id)
                && record.material.is_some()
                && record.origin == normalized
            {
                return Ok(Some(id));
            }
        }
        Ok(None)
    }
    /// Find the first active (non-tombstone) credential id and its origin for host-wide
    /// `forge.providers` probes. Returns metadata only — never secret material.
    pub fn find_any(&self) -> Result<Option<(CredentialId, String)>, CredentialError> {
        let lock = self.store.consume_lock();
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut names = self.store.names().map_err(|_| CredentialError::Storage)?;
        names.sort();
        for name in names {
            let Some(uuid) = name.strip_prefix("credential-") else {
                continue;
            };
            let Ok(id) = CredentialId::parse(uuid) else {
                continue;
            };
            if let Ok(Some(record)) = self.load(&id)
                && record.material.is_some()
            {
                return Ok(Some((id, record.origin)));
            }
        }
        Ok(None)
    }
}

pub struct ConfiguredCredentialSource {
    store: Arc<CredentialStore>,
    id: CredentialId,
    reader: Option<Arc<dyn ReferenceReader>>,
}
#[async_trait]
impl CredentialSource for ConfiguredCredentialSource {
    async fn snapshot(&self) -> Result<CredentialSnapshot, CredentialError> {
        let record = {
            let lock = self.store.store.consume_lock();
            let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
            self.store
                .load(&self.id)?
                .ok_or(CredentialError::Unavailable)?
        };
        if let Some(app) = &record.app
            && !self.store.app_admitted(&record.origin, app)
        {
            return Err(CredentialError::Unavailable);
        }
        let material = record.material.ok_or(CredentialError::Unavailable)?;
        let value = match material {
            StoredMaterial::Value(value) => SecretValue::new(value),
            StoredMaterial::Reference(reference) => {
                let reader = self.reader.as_deref().ok_or(CredentialError::Unavailable)?;
                secrets::read_reference(reader, &reference)
                    .await
                    .map_err(|_| CredentialError::Unavailable)?
            }
        };
        let metadata = checked_metadata(
            CredentialMetadata {
                provider: record.provider,
                origin: record.origin,
                account: record.account,
                secret_kind: record.secret_kind,
            },
            false,
        )?;
        let snapshot = CredentialSnapshot::make(
            metadata,
            value,
            Some(ConfiguredFence {
                store: self.store.clone(),
                id: self.id.clone(),
                generation: record.generation,
            }),
        )?;
        // A slow vault read cannot revive a disconnected or rotated record.
        let lock = self.store.store.consume_lock();
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        let current = self.store.load(&self.id)?.ok_or(CredentialError::Changed)?;
        if current.generation != record.generation || current.material.is_none() {
            return Err(CredentialError::Changed);
        }
        Ok(snapshot)
    }
}

fn checked_metadata(
    mut metadata: CredentialMetadata,
    require_account: bool,
) -> Result<CredentialMetadata, CredentialError> {
    let valid =
        |s: &str| !s.trim().is_empty() && s.len() <= 512 && !s.chars().any(char::is_control);
    if !valid(&metadata.provider)
        || metadata.provider != metadata.provider.trim()
        || !metadata
            .provider
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        || metadata
            .account
            .as_ref()
            .is_some_and(|a| !valid(a) || a != a.trim())
        || (require_account && metadata.account.is_none())
    {
        return Err(CredentialError::Invalid);
    }
    metadata.provider.make_ascii_lowercase();
    if (metadata.provider == "bitbucket") != metadata.secret_kind.is_some() {
        return Err(CredentialError::Invalid);
    }
    let parsed = url::Url::parse(&metadata.origin).map_err(|_| CredentialError::Invalid)?;
    if !matches!(parsed.scheme(), "http" | "https")
        || parsed.host_str().is_none()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.path() != "/"
        || parsed.query().is_some()
        || parsed.fragment().is_some()
    {
        return Err(CredentialError::Invalid);
    }
    metadata.origin = parsed.origin().ascii_serialization();
    Ok(metadata)
}
fn checked_material(material: CredentialMaterial) -> Result<StoredMaterial, CredentialError> {
    match material {
        CredentialMaterial::Value(value) if !value.expose().is_empty() => {
            Ok(StoredMaterial::Value(value.into_inner()))
        }
        CredentialMaterial::Reference(reference) => {
            // Validate even references constructed directly in Rust.
            let json = serde_json::to_value(reference).map_err(|_| CredentialError::Invalid)?;
            let reference = serde_json::from_value(json).map_err(|_| CredentialError::Invalid)?;
            Ok(StoredMaterial::Reference(reference))
        }
        _ => Err(CredentialError::Invalid),
    }
}
