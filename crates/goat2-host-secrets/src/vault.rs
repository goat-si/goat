//! Host-managed metadata-only secrets vault (`<data_dir>/secrets`).
//!
//! Values are sealed records (`managed-secret-<id>.vault`, [envelope]) under a master key from the
//! system keyring or a configured backend ([crate::keyring]). Without a usable key every operation
//! that needs a value fails with [VaultError::Unavailable]; none falls back to plaintext. Values an
//! older version stored as plaintext are sealed when the vault is opened ([crate::migration]).
//! Metadata descriptors live separately in `<data_dir>/secrets/managed-secrets.json` (`0600`), and
//! a record only opens with the scope and domain it was created with. A typed item ([items]) seals its own instead.
//!
//! Security invariant: raw secret values are NEVER written into `managed-secrets.json`, NEVER
//! returned from any vault method, NEVER logged, and NEVER echoed in error strings or `Debug`
//! representations.

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};

use goat2_contracts::{
    HostSecret, KeychainTier, MAX_MANAGED_SECRET_DESCRIPTION_UTF16,
    MAX_MANAGED_SECRET_DOMAIN_CHARS, MAX_MANAGED_SECRET_NAME_UTF16, MAX_MANAGED_SECRET_VALUE_BYTES,
    ManagedSecretEntry, SecretPlaintext, SecretScope, ThreadId, VaultAgentAccessPolicy,
    VaultAuditAction, VaultBackendKind, VaultItemKind, VaultLockStatus,
};
use serde::{Deserialize, Serialize};

use super::keyring::{VaultBackend, VaultKeys, blocking, default_keys};
use super::migration::{managed_record, plaintext_names};
use super::requests::{Clock, normalize_secret_origin};
use super::store::{FileSecretStore, write_verified};
use envelope::Format;
use items::{
    Identity, VaultItem, fits_site, is_listed_by_name, is_listed_for, is_never_shared,
    is_read_by_name,
};
pub(crate) use logins::LoginChecks;
pub(crate) use person_lock::PersonLock;
use records::{MigrationState, VaultCore};

mod audit;
mod edit;
pub(crate) mod envelope;
pub mod fill_marker;
mod for_agent;
mod for_app;
pub mod items;
mod logins;
pub mod password_gen;
mod person_lock;
pub(crate) mod records;
pub mod totp;

pub use fill_marker::{
    FILL_MARKER_ERROR_MESSAGE, FILL_MARKER_GUIDANCE, FILL_MARKER_REFUSED_CODE, FillMarkerError,
    contains_vault_fill_marker, refuse_vault_fill_marker,
};
pub use for_agent::{
    AgentCreateLoginInput, AgentCustomFieldInput, AgentLoginField, AgentSaveMode, AgentSaveOutcome,
    AgentSiteBindingAttempt, AgentUpdateInput, AgentVaultError, AgentVaultMutationSummary,
    ResolvedLoginField,
};
pub use for_app::{AppUse, AppValue, AppValueError};
pub use password_gen::{
    PasswordGenError, PasswordGenerationSpec, generate_password, validate_generation_spec,
};
pub use totp::{
    DecodedTotpQr, MAX_VIEWPORT_DIMENSION, MAX_VIEWPORT_IMAGE_BYTES, TotpEnrollError,
    TotpEnrollTarget, TotpEnrollmentSummary, decode_totp_qr_from_image,
};

/// Metadata index filename inside `<data_dir>/secrets`.
const INDEX_FILENAME: &str = "managed-secrets.json";

/// Prefix of every managed secret's record name.
pub(crate) const VALUE_KEY_PREFIX: &str = "managed-secret-";

/// Maximum number of host-managed secrets stored in one vault.
pub const MAX_MANAGED_SECRETS: usize = 1024;

/// Metadata index schema persisted to `<data_dir>/secrets/managed-secrets.json`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct VaultIndexFile {
    #[serde(default)]
    entries: Vec<ManagedSecretEntry>,
}

/// Input for creating a host-managed secret.
#[derive(Clone)]
pub struct CreateManagedSecretInput {
    pub name: String,
    pub scope: SecretScope,
    pub domain: Option<String>,
    pub description: Option<String>,
    pub value: SecretPlaintext,
}

impl std::fmt::Debug for CreateManagedSecretInput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CreateManagedSecretInput")
            .field("name", &self.name)
            .field("scope", &self.scope)
            .field("domain", &self.domain)
            .field("description", &self.description)
            .field("value", &"<redacted>")
            .finish()
    }
}

/// Fixed-message vault errors. Never echoes raw secret values or untrusted input.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum VaultError {
    #[error("Secret name is invalid.")]
    InvalidName,
    #[error("Secret domain is invalid.")]
    InvalidDomain,
    #[error("Secret description is invalid.")]
    InvalidDescription,
    #[error("Secret value cannot be empty.")]
    EmptyValue,
    #[error("Secret value exceeds the maximum allowed size.")]
    ValueTooLarge,
    #[error("Secret id is required.")]
    InvalidId,
    #[error("A secret with that name already exists.")]
    AlreadyExists,
    #[error("Secret not found.")]
    NotFound,
    #[error("Maximum number of stored secrets reached.")]
    CapacityReached,
    #[error("Secrets vault is not available on this host.")]
    Unavailable,
    #[error("Failed to persist secret changes.")]
    Storage,
    /// Until a person unlocks it.
    #[error("The Vault is locked.")]
    Locked,
    /// Too soon after a wrong passphrase, while another one is tried, or after many page logins.
    #[error("Wait a moment before you try again.")]
    TryLater,
    /// The item's kind or its owner's choice rules this use out.
    #[error("This Vault item cannot be used that way.")]
    Refused,
    /// Only from a master key rotation: sealed values exist that the metadata index does not list.
    #[error(
        "The vault holds secret values that its list does not name. This rotation changed nothing."
    )]
    UnlistedValues,
}

impl VaultError {
    /// Stable low-cardinality tag safe for logs.
    pub fn kind(self) -> &'static str {
        match self {
            Self::InvalidName => "invalid_name",
            Self::InvalidDomain => "invalid_domain",
            Self::InvalidDescription => "invalid_description",
            Self::EmptyValue => "empty_value",
            Self::ValueTooLarge => "value_too_large",
            Self::InvalidId => "invalid_id",
            Self::AlreadyExists => "already_exists",
            Self::NotFound => "not_found",
            Self::CapacityReached => "capacity_reached",
            Self::Unavailable => "unavailable",
            Self::Storage => "storage",
            Self::Locked => "vault_locked",
            Self::TryLater => "try_later",
            Self::Refused => "refused",
            Self::UnlistedValues => "unlisted_values",
        }
    }
}

/// Why [ManagedSecretsVault::resolve_for_origin] gave no value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ResolveSecretError {
    #[error("That secret is saved for another site.")]
    OriginMismatch,
    #[error(transparent)]
    Vault(#[from] VaultError),
}

impl ResolveSecretError {
    /// Stable code for replies and logs.
    pub fn code(self) -> &'static str {
        match self {
            Self::OriginMismatch => "origin_mismatch",
            Self::Vault(error) => error.kind(),
        }
    }
}

/// How the vault keeps its key. No secret.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VaultStatus {
    pub backend: VaultBackendKind,
    /// macOS: which keychain holds the active key. `None` before the first secret and elsewhere.
    pub keychain_tier: Option<KeychainTier>,
    /// `None` before the first secret.
    pub key_epoch: Option<u64>,
    /// Plaintext of an older version is still being sealed.
    pub migrating: bool,
    /// Records are still moving to the active key.
    pub rotating: bool,
    /// Plaintext files an older version wrote after the vault was sealed. They are never read;
    /// setting or revoking that secret deletes its file.
    pub plaintext_left: usize,
}

/// Process-wide per-canonical-dir vault locks so separate `ManagedSecretsVault::open` handles
/// targeting the same secrets folder serialize cleanly across list/create/rotate/revoke/read.
static VAULT_DIR_LOCKS: LazyLock<Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

fn vault_dir_lock(dir: &Path) -> Arc<Mutex<()>> {
    let key = fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    let mut map = VAULT_DIR_LOCKS.lock().unwrap_or_else(|p| p.into_inner());
    map.entry(key)
        .or_insert_with(|| Arc::new(Mutex::new(())))
        .clone()
}

/// Authoritative sealed form of an existing entry, verified under the vault lock.
enum SealedEntry {
    Item(Box<VaultItem>),
    RawValue,
}

/// Validated metadata and content for a new vault entry.
struct NewEntry {
    name: String,
    scope: SecretScope,
    domain: Option<String>,
    description: Option<String>,
    content: Content,
}

/// What a new entry seals.
enum Content {
    Value(SecretPlaintext),
    Item(VaultItem),
}

/// What a person picked: a raw value, or an item with everything in it.
pub(crate) enum Picked {
    Value(HostSecret<Vec<u8>>),
    Item(VaultItem),
}

/// A value with the places it may go, all from the one record that was opened.
pub(crate) struct NamedSecret {
    pub id: String,
    /// `None` when the owner set no rule, as for every raw value.
    pub access: Option<VaultAgentAccessPolicy>,
    pub domain: Option<String>,
    pub allowed_hosts: Vec<String>,
    pub value: SecretPlaintext,
}

impl NamedSecret {
    /// `None` without a rule. One this build does not know counts as "ask every time".
    pub fn rule(&self) -> Option<VaultAgentAccessPolicy> {
        self.access.clone().map(|access| match access {
            VaultAgentAccessPolicy::Unknown(_) => VaultAgentAccessPolicy::AskEveryTime,
            known => known,
        })
    }
}

/// Whether an agent may use a value with this sealed rule when no person was asked: "use without asking", or no rule
/// (owner 2026-12-31).
pub fn goes_without_card(rule: Option<&VaultAgentAccessPolicy>) -> bool {
    matches!(rule, None | Some(VaultAgentAccessPolicy::AutoUse))
}

/// Owner-only host-managed secrets vault separating metadata from raw values.
pub struct ManagedSecretsVault {
    dir: PathBuf,
    index_path: PathBuf,
    core: VaultCore,
    dir_lock: Arc<Mutex<()>>,
    clock: Clock,
}

impl std::fmt::Debug for ManagedSecretsVault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ManagedSecretsVault")
            .field("dir", &self.dir)
            .finish()
    }
}

impl ManagedSecretsVault {
    /// Opens `<dir>` (`<data_dir>/secrets`) with owner-only permissions (`0700`) and the
    /// configured backend. Seals plaintext an older version left and finishes an interrupted key
    /// rotation first.
    pub fn open(dir: impl Into<PathBuf>, clock: Clock) -> Result<Self, VaultError> {
        Self::open_with_keys(dir.into(), clock, default_keys())
    }

    /// [Self::open] with an explicit backend instead of the configured one.
    pub fn open_with_backend(
        dir: impl Into<PathBuf>,
        clock: Clock,
        backend: VaultBackend,
    ) -> Result<Self, VaultError> {
        Self::open_with_keys(dir.into(), clock, backend.into_keys())
    }

    pub(crate) fn open_with_keys(
        dir: PathBuf,
        clock: Clock,
        keys: Option<Arc<VaultKeys>>,
    ) -> Result<Self, VaultError> {
        let keys = keys.ok_or(VaultError::Unavailable)?;
        FileSecretStore::open(&dir).map_err(|e| {
            tracing::warn!(
                kind = e.kind(),
                "managed secrets vault could not open store"
            );
            VaultError::Unavailable
        })?;
        let index_path = dir.join(INDEX_FILENAME);
        tighten_if_present(&index_path);
        audit::tighten(&dir);
        let dir_lock = vault_dir_lock(&dir);
        let core = VaultCore::new(&dir, keys).locked_by_a_person();
        if !core.is_locked() && core.has_unfinished_work()? {
            core.finish_work()?;
        }
        let vault = Self {
            dir,
            index_path,
            core,
            dir_lock,
            clock,
        };
        if !vault.core.is_locked()
            && !crate::outbound_egress_guard::is_vault_dir_hydrated(&vault.dir)
        {
            vault.hydrate_live_fingerprints();
        }
        Ok(vault)
    }

    /// Returns the last classified keychain/wallet failure observed on a vault key operation
    /// (distinguishing `BiometricAuthRequired` and `KeychainLocked` from `CredentialMissing`).
    pub fn last_keychain_failure(&self) -> Option<crate::keyring::KeychainProbeFailure> {
        self.core.last_keychain_failure()
    }

    /// Lists metadata-only entries sorted deterministically by name, then id.
    /// Never reads secret values.
    pub fn list(&self) -> Result<Vec<ManagedSecretEntry>, VaultError> {
        let _dir_guard = self.dir_lock.lock().unwrap_or_else(|p| p.into_inner());
        let mut entries = self.read_index()?.entries;
        sort_entries(&mut entries);
        Ok(entries)
    }

    /// Host-internal lookup of a secret's plaintext value by exact case-insensitive name.
    ///
    /// Security invariant: callers MUST pass a hardcoded allowlisted name. A name from an agent is
    /// allowed only after checking that the request goes to the site saved with that secret
    /// ([Self::resolve_for_origin] checks both at once). Callers MUST keep the returned
    /// [SecretPlaintext] strictly in-memory (never logged, serialized, or returned in tool/API
    /// responses).
    pub fn read_secret_value_by_name(
        &self,
        name: &str,
    ) -> Result<Option<SecretPlaintext>, VaultError> {
        Ok(self.read_named(name)?.map(|named| named.value))
    }

    /// The value under this name and where it may go, all from the record that was opened: a site looked up apart from the
    /// value may belong to another state of the files. An item counts only when its sealed name agrees with the
    /// list and its owner shares it. Logins, cards and code generators are never found this way.
    pub(crate) fn read_named(&self, name: &str) -> Result<Option<NamedSecret>, VaultError> {
        let name = validate_name(name)?;
        let _dir_guard = self.dir_lock.lock().unwrap_or_else(|p| p.into_inner());
        let index = self.read_index()?;
        let named = |e: &&ManagedSecretEntry| e.name.eq_ignore_ascii_case(&name);
        for entry in index.entries.iter().filter(named) {
            let record = managed_record(entry);
            let named = if self.core.is_item(&record)? {
                let item = match self.read_item(entry) {
                    Err(_) if !is_listed_by_name(entry) => continue,
                    item => item?,
                };
                let shared = is_read_by_name(&item.kind())
                    && item.name.eq_ignore_ascii_case(&name)
                    && item.access != Some(VaultAgentAccessPolicy::NeverShare);
                let Some(value) = item.single_value().filter(|_| shared) else {
                    continue;
                };
                NamedSecret {
                    domain: item.domain.clone(),
                    id: entry.id.clone(),
                    access: item.access.clone(),
                    allowed_hosts: item.allowed_hosts().to_vec(),
                    value: SecretPlaintext::new(value.as_str().trim()),
                }
            } else {
                let Some(value) = self.core.open_record(&record)? else {
                    return Ok(None);
                };
                let value = std::str::from_utf8(value.expose()).map_err(|_| VaultError::Storage)?;
                NamedSecret {
                    domain: entry.domain.clone(),
                    id: entry.id.clone(),
                    access: None,
                    allowed_hosts: Vec::new(),
                    value: SecretPlaintext::new(value.trim()),
                }
            };
            if !named.value.as_str().is_empty() {
                crate::outbound_egress_guard::sync_vault_entry_fingerprints(
                    &self.dir,
                    &named.id,
                    &[named.value.as_str()],
                );
                return Ok(Some(named));
            }
            return Ok(None);
        }
        Ok(None)
    }

    /// The value of secret `id` for `thread` of another machine that asks for `canonical_origin`, by the rule of
    /// [Self::pick_for_origin]. Refuses logins, cards and code generators.
    pub fn resolve_for_origin(
        &self,
        id: &str,
        canonical_origin: &str,
        thread: &ThreadId,
    ) -> Result<HostSecret<Vec<u8>>, ResolveSecretError> {
        let value = match self.pick_for_origin(id, canonical_origin)? {
            Picked::Value(value) => value,
            Picked::Item(item) => match item.single_value() {
                Some(value) if is_read_by_name(&item.kind()) => {
                    HostSecret::new(value.as_str().as_bytes().to_vec())
                }
                _ => return Err(VaultError::Refused.into()),
            },
        };
        self.record_use(id, Some(thread), canonical_origin, false)?;
        Ok(value)
    }

    /// What a person picked for a request from `canonical_origin` ([normalize_secret_origin]'s output), only when it is
    /// saved for exactly that site: a domain that is an origin must equal it, a bare host matches https on its default
    /// port, and a secret without a domain matches nothing. An API key also matches its allowed hosts, and a card without
    /// a site matches every site. The value stays in the host and never goes to a client.
    pub(crate) fn pick_for_origin(
        &self,
        id: &str,
        canonical_origin: &str,
    ) -> Result<Picked, ResolveSecretError> {
        let id = validate_id(id)?;
        let _dir_guard = self.dir_lock.lock().unwrap_or_else(|p| p.into_inner());
        let index = self.read_index()?;
        let entry = index
            .entries
            .iter()
            .find(|e| e.id == id)
            .ok_or(VaultError::NotFound)?;
        if self.core.is_item(&managed_record(entry))? {
            let item = self.read_item(entry)?;
            let mut hosts = item.allowed_hosts().iter();
            if !fits_site(&item.kind(), item.domain.as_deref(), canonical_origin)
                && !hosts.any(|host| saved_for_origin(Some(host), canonical_origin))
            {
                return Err(ResolveSecretError::OriginMismatch);
            }
            if item.access == Some(VaultAgentAccessPolicy::NeverShare) {
                return Err(VaultError::Refused.into());
            }
            let vals = item.fingerprint_values();
            crate::outbound_egress_guard::sync_vault_entry_fingerprints(
                &self.dir, &entry.id, &vals,
            );
            return Ok(Picked::Item(item));
        }
        if !saved_for_origin(entry.domain.as_deref(), canonical_origin) {
            return Err(ResolveSecretError::OriginMismatch);
        }
        let value = self.core.open_record(&managed_record(entry))?;
        let value = value.ok_or(VaultError::NotFound)?;
        if let Ok(text) = std::str::from_utf8(value.expose()) {
            crate::outbound_egress_guard::sync_vault_entry_fingerprints(
                &self.dir,
                &entry.id,
                &[text.trim()],
            );
        }
        Ok(Picked::Value(value))
    }

    /// The metadata of every secret that [Self::resolve_for_origin] would give another machine for this site, by the list
    /// alone. Reads no value.
    pub fn items_for_origin(
        &self,
        canonical_origin: &str,
    ) -> Result<Vec<ManagedSecretEntry>, VaultError> {
        let mut entries = self.list()?;
        entries.retain(|entry| {
            is_listed_by_name(entry)
                && !is_never_shared(entry)
                && is_listed_for(entry, canonical_origin)
        });
        Ok(entries)
    }

    /// What the owner lets an agent do with the value [Self::read_secret_value_by_name] reads, from the sealed record.
    /// `None` for a secret without a rule. A rule this build does not know and a secret that is not there count as "ask
    /// every time".
    pub fn agent_access(&self, name: &str) -> Result<Option<VaultAgentAccessPolicy>, VaultError> {
        Ok(self
            .read_named(name)?
            .map_or(Some(VaultAgentAccessPolicy::AskEveryTime), |named| {
                named.rule()
            }))
    }

    /// The backend and key in use. Reads no key.
    pub fn status(&self) -> Result<VaultStatus, VaultError> {
        let state = self.core.read_state()?;
        let plaintext_left = plaintext_names(&self.dir)?.len();
        Ok(VaultStatus {
            plaintext_left,
            backend: self.core.kind(),
            keychain_tier: state.as_ref().and_then(|s| s.active.keychain_tier),
            key_epoch: state.as_ref().map(|s| s.active.epoch),
            migrating: state
                .as_ref()
                .is_some_and(|s| s.migration == MigrationState::InProgress),
            rotating: state.is_some_and(|s| s.retiring.is_some()),
        })
    }

    /// Seals every record under a new master key and deletes the old one. Interrupted, it is
    /// finished by the next open; every listed value stays readable meanwhile. Records that open
    /// cannot move, such as one missing from the metadata index, keep it unfinished.
    ///
    /// Fails with [VaultError::UnlistedValues], before it changes any file or key, when a sealed
    /// value is missing from the metadata index.
    pub fn rotate_master_key(&self) -> Result<(), VaultError> {
        let _dir_guard = self.dir_lock.lock().unwrap_or_else(|p| p.into_inner());
        self.core.rotate_master_key()
    }

    /// Whether `candidate` is the passphrase of this vault. It is tried on the vault's own key file: neither a key already
    /// in memory nor the configured passphrase answers for it, and asking unlocks, locks and records nothing. Unavailable
    /// when the vault has no passphrase or its key file cannot be read.
    #[cfg(test)]
    pub(crate) fn verify_passphrase(
        &self,
        candidate: HostSecret<String>,
    ) -> Result<bool, VaultError> {
        self.core.verify_passphrase(candidate)
    }

    /// Whether [Self::lock] was called since the start of this process and no [Self::unlock] since.
    pub fn is_locked(&self) -> bool {
        self.core.is_locked()
    }

    /// None when nobody can lock this Vault: it has no passphrase, or nothing in it yet. Reads one small file and finishes no
    /// earlier work, because it is asked for often.
    pub fn lock_status(dir: &Path) -> Option<VaultLockStatus> {
        let keys = default_keys().filter(|keys| keys.kind() == VaultBackendKind::PassphraseKdf)?;
        VaultCore::new(dir, keys).locked_by_a_person().lock_status()
    }

    /// Gives no value until [Self::unlock]. The MCP sign-ins, which share the key, go on. Only for a Vault with a
    /// passphrase: nothing could unlock another one before the next start.
    pub fn lock(&self) -> Result<(), VaultError> {
        let res = self.core.lock();
        if res.is_ok() {
            crate::outbound_egress_guard::clear_vault_dir_fingerprints(&self.dir);
        }
        res
    }

    /// A wrong passphrase leaves it as it is, and the next one has to wait.
    pub fn unlock(&self, passphrase: HostSecret<String>) -> Result<(), VaultError> {
        self.core.open_lock(passphrase)?;
        self.hydrate_live_fingerprints();
        Ok(())
    }

    /// The rule the list gives for this name, for display. [Self::agent_access] reads the sealed one.
    pub fn listed_access(&self, name: &str) -> Result<Option<VaultAgentAccessPolicy>, VaultError> {
        let entry = match self.find_by_name(name) {
            Err(VaultError::InvalidName) => None,
            found => found?,
        };
        Ok(entry.and_then(|entry| entry.vault?.agent_access))
    }

    /// Whether [Self::find_by_name] finds an entry.
    pub fn has_secret_by_name(&self, name: &str) -> Result<bool, VaultError> {
        Ok(self.find_by_name(name)?.is_some())
    }

    /// The entry [Self::read_secret_value_by_name] would read, by the list alone. Never a login, card or code generator with
    /// the same name.
    pub fn find_by_name(&self, name: &str) -> Result<Option<ManagedSecretEntry>, VaultError> {
        let name = validate_name(name)?;
        let mut entries = self.list()?.into_iter();
        Ok(entries.find(|e| e.name.eq_ignore_ascii_case(&name) && is_listed_by_name(e)))
    }

    /// Creates a new secret: its value as a sealed record, only metadata in `managed-secrets.json`.
    pub fn create(
        &self,
        input: CreateManagedSecretInput,
    ) -> Result<ManagedSecretEntry, VaultError> {
        let name = validate_name(&input.name)?;
        let domain = validate_domain(input.domain.as_deref())?;
        let description = validate_description(input.description.as_deref())?;
        validate_plaintext(&input.value)?;
        let content = Content::Value(input.value);
        self.add(name, input.scope, domain, description, content)
    }

    fn add(
        &self,
        name: String,
        scope: SecretScope,
        domain: Option<String>,
        description: Option<String>,
        content: Content,
    ) -> Result<ManagedSecretEntry, VaultError> {
        let _dir_guard = self.dir_lock.lock().unwrap_or_else(|p| p.into_inner());
        blocking(|| {
            // Held until the metadata is written: a rotation elsewhere never sees half a create.
            let held = self.core.hold()?;
            self.add_held(&held, name, scope, domain, description, content)
        })
    }

    fn add_held(
        &self,
        held: &records::Held<'_>,
        name: String,
        scope: SecretScope,
        domain: Option<String>,
        description: Option<String>,
        content: Content,
    ) -> Result<ManagedSecretEntry, VaultError> {
        let entry = NewEntry {
            name,
            scope,
            domain,
            description,
            content,
        };
        match self.add_held_checked(held, entry, || Ok::<(), std::convert::Infallible>(())) {
            Ok(entry) => Ok(entry),
            Err(AgentVaultError::Vault(err)) => Err(err),
            Err(_) => Err(VaultError::Storage),
        }
    }

    /// By the list, and by what each item has sealed.
    fn refuse_clash(
        &self,
        unlocked: &records::Unlocked<'_>,
        others: &[ManagedSecretEntry],
        new: &Identity<'_>,
    ) -> Result<(), VaultError> {
        for listed in others {
            let record = managed_record(listed);
            if new.clashes(&Identity::listed(listed))
                || self.core.is_item(&record)?
                    && match unlocked.open_item(&record) {
                        Ok(item) => new.clashes(&item.identity()),
                        Err(_) => new.may_clash(&Identity::listed(listed)),
                    }
            {
                return Err(VaultError::AlreadyExists);
            }
        }
        Ok(())
    }

    /// Replaces the value of an existing secret and updates its `rotatedAt` timestamp. Refuses a login, so a key that is
    /// set by its name never becomes the password of a login with the same name.
    pub fn rotate(
        &self,
        id: &str,
        value: SecretPlaintext,
    ) -> Result<ManagedSecretEntry, VaultError> {
        self.replace_value(id, value, false)
    }

    /// Gives a login a new password and keeps the earlier ones in the item.
    pub fn change_password(
        &self,
        id: &str,
        password: SecretPlaintext,
    ) -> Result<ManagedSecretEntry, VaultError> {
        self.replace_value(id, password, true)
    }

    fn replace_value(
        &self,
        id: &str,
        value: SecretPlaintext,
        of_login: bool,
    ) -> Result<ManagedSecretEntry, VaultError> {
        let _dir_guard = self.dir_lock.lock().unwrap_or_else(|p| p.into_inner());
        blocking(|| self.replace_held(&self.core.hold()?, id, value, of_login))
    }

    /// Opens the authoritative sealed form of `entry` under an already-held lock and unlocked key.
    /// Fails closed if the record is missing, unreadable, or rolled back from a typed item.
    fn open_entry_sealed(
        &self,
        unlocked: &records::Unlocked<'_>,
        entry: &ManagedSecretEntry,
    ) -> Result<SealedEntry, VaultError> {
        let record = managed_record(entry);
        match self.core.format_of(&record)? {
            Some(Format::Item) => Ok(SealedEntry::Item(Box::new(unlocked.open_item(&record)?))),
            Some(Format::Value) => {
                // Proves the record opens for the listed site and was not rolled back from a typed item.
                unlocked
                    .open_sealed_record(Format::Value, &record)?
                    .ok_or(VaultError::Storage)?;
                Ok(SealedEntry::RawValue)
            }
            None => Err(VaultError::Storage),
        }
    }

    fn replace_held(
        &self,
        held: &records::Held<'_>,
        id: &str,
        value: SecretPlaintext,
        of_login: bool,
    ) -> Result<ManagedSecretEntry, VaultError> {
        let id = validate_id(id)?;
        validate_plaintext(&value)?;
        let mut index = self.read_index()?;
        let before = index.clone();
        let entry = index
            .entries
            .iter_mut()
            .find(|e| e.id == id)
            .ok_or(VaultError::NotFound)?;
        let unlocked = self.core.unlock_to_write(held)?;
        let record = managed_record(entry);
        let plain;
        let (format, bytes, fp_vals): (Format, &[u8], Vec<String>) =
            match self.open_entry_sealed(&unlocked, entry)? {
                SealedEntry::Item(mut item) => {
                    if (item.kind() == VaultItemKind::Login) != of_login {
                        return Err(VaultError::Refused);
                    }
                    item.replace_value(value)?;
                    entry.vault = Some(item.summary());
                    let vals = item
                        .fingerprint_values()
                        .into_iter()
                        .map(str::to_owned)
                        .collect();
                    plain = item.to_plain()?;
                    (Format::Item, plain.as_slice(), vals)
                }
                SealedEntry::RawValue if of_login => return Err(VaultError::Refused),
                SealedEntry::RawValue => (
                    Format::Value,
                    value.as_str().as_bytes(),
                    vec![value.as_str().trim().to_owned()],
                ),
            };
        entry.rotated_at = Some(goat2_engine_api::rfc3339_ms((self.clock)()));
        let updated = entry.clone();
        unlocked.replace_record(
            format,
            &record,
            bytes,
            || self.write_index(&index),
            || self.put_index_back(&before),
        )?;
        let fp_refs: Vec<&str> = fp_vals.iter().map(String::as_str).collect();
        crate::outbound_egress_guard::sync_vault_entry_fingerprints(
            &self.dir,
            &updated.id,
            &fp_refs,
        );
        self.record_change(VaultAuditAction::Changed, &updated.id);
        Ok(updated)
    }

    /// Revokes a secret: removes its value first (failing toward revoking), then its metadata.
    /// Works while the key is unavailable, once the vault is open.
    pub fn revoke(&self, id: &str) -> Result<String, VaultError> {
        let id = validate_id(id)?;

        let _dir_guard = self.dir_lock.lock().unwrap_or_else(|p| p.into_inner());
        // Waiting for another process may block.
        let held = blocking(|| self.core.hold())?;
        // The key counts the removal, so that an older copy of the folder does not bring the value back.
        if self.is_locked() {
            return Err(VaultError::Locked);
        }
        let mut index = self.read_index()?;

        let pos = index
            .entries
            .iter()
            .position(|e| e.id == id)
            .ok_or(VaultError::NotFound)?;
        self.core
            .remove(&held, &managed_record(&index.entries[pos]))?;

        index.entries.remove(pos);
        self.write_index(&index)?;
        self.core.count_removal(&held);
        crate::outbound_egress_guard::remove_vault_entry_fingerprint(&self.dir, &id);
        self.record_change(VaultAuditAction::Deleted, &id);
        Ok(id)
    }

    fn read_index(&self) -> Result<VaultIndexFile, VaultError> {
        read_index_file(&self.index_path)
    }

    fn put_index_back(&self, before: &VaultIndexFile) {
        if self.write_index(before).is_err() {
            tracing::warn!("the previous secrets metadata could not be put back");
        }
    }

    fn write_index(&self, index: &VaultIndexFile) -> Result<(), VaultError> {
        let bytes = serde_json::to_vec_pretty(index).map_err(|_| VaultError::Storage)?;
        goat2_engine_api::private_fs::create_private_dir_all(&self.dir)
            .and_then(|()| write_verified(&self.index_path, &bytes))
            .map_err(|_| {
                tracing::warn!("managed secrets metadata index could not be persisted");
                VaultError::Storage
            })
    }
}

fn read_index_file(path: &Path) -> Result<VaultIndexFile, VaultError> {
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice::<VaultIndexFile>(&bytes).map_err(|_| {
            tracing::warn!("managed secrets metadata index failed to parse");
            VaultError::Storage
        }),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(VaultIndexFile::default()),
        Err(_) => {
            tracing::warn!("managed secrets metadata index could not be read");
            Err(VaultError::Storage)
        }
    }
}

/// The metadata of every managed secret in `dir`, for the migration and key rotation.
pub(crate) fn read_index_entries(dir: &Path) -> Result<Vec<ManagedSecretEntry>, VaultError> {
    Ok(read_index_file(&dir.join(INDEX_FILENAME))?.entries)
}

/// The origin or host text a record is bound to. This text is part of every stored envelope: a
/// change here makes existing records unreadable.
pub(crate) fn normalized_binding_origin(domain: Option<&str>) -> String {
    let domain = domain.unwrap_or_default().trim();
    if domain.contains("://")
        && let Ok(url) = url::Url::parse(domain)
    {
        return url.origin().ascii_serialization();
    }
    domain.trim_end_matches('.').to_ascii_lowercase()
}

/// See [ManagedSecretsVault::resolve_for_origin].
pub fn saved_for_origin(domain: Option<&str>, canonical_origin: &str) -> bool {
    if normalize_secret_origin(canonical_origin).as_deref() != Some(canonical_origin) {
        return false;
    }
    saved_site(domain).as_deref() == Some(canonical_origin)
}

/// The origin of the site that `domain` names; `None` when it names none.
fn saved_site(domain: Option<&str>) -> Option<String> {
    let domain = domain.unwrap_or_default().trim();
    if domain.contains("://") {
        return normalize_secret_origin(domain);
    }
    // A bare host only: with a port, path or user in it, it is not one.
    let host = domain.trim_end_matches('.');
    let bare = !host.is_empty() && !host.contains([':', '/', '@', '?', '#', '\\']);
    bare.then(|| normalize_secret_origin(&format!("https://{host}")))?
}

fn new_secret_id() -> String {
    format!("sec_{}", uuid::Uuid::new_v4().simple())
}

fn sort_entries(entries: &mut [ManagedSecretEntry]) {
    entries.sort_by(|a, b| {
        a.name
            .to_ascii_lowercase()
            .cmp(&b.name.to_ascii_lowercase())
            .then_with(|| a.id.cmp(&b.id))
    });
}

fn validate_name(raw: &str) -> Result<String, VaultError> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.encode_utf16().count() > MAX_MANAGED_SECRET_NAME_UTF16
        || trimmed == "."
        || trimmed == ".."
        || trimmed.contains(['/', '\\', '\0'])
        || trimmed.bytes().any(|b| b < 0x20 || b == 0x7f)
    {
        return Err(VaultError::InvalidName);
    }
    Ok(trimmed.to_owned())
}

fn validate_domain(raw: Option<&str>) -> Result<Option<String>, VaultError> {
    let Some(raw) = raw else {
        return Ok(None);
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if trimmed.chars().count() > MAX_MANAGED_SECRET_DOMAIN_CHARS
        || trimmed
            .chars()
            .any(|c| c.is_whitespace() || (c as u32) < 0x20 || c as u32 == 0x7f)
    {
        return Err(VaultError::InvalidDomain);
    }
    Ok(Some(trimmed.to_owned()))
}

fn validate_description(raw: Option<&str>) -> Result<Option<String>, VaultError> {
    let Some(raw) = raw else {
        return Ok(None);
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if trimmed.encode_utf16().count() > MAX_MANAGED_SECRET_DESCRIPTION_UTF16
        || trimmed
            .bytes()
            .any(|b| (b < 0x20 && b != b'\n' && b != b'\t') || b == 0x7f)
    {
        return Err(VaultError::InvalidDescription);
    }
    Ok(Some(trimmed.to_owned()))
}

fn validate_plaintext(value: &SecretPlaintext) -> Result<(), VaultError> {
    let raw = value.as_str();
    if raw.trim().is_empty() {
        return Err(VaultError::EmptyValue);
    }
    if raw.len() > MAX_MANAGED_SECRET_VALUE_BYTES {
        return Err(VaultError::ValueTooLarge);
    }
    Ok(())
}

fn validate_id(raw: &str) -> Result<String, VaultError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(VaultError::InvalidId);
    }
    let Some(hex) = trimmed.strip_prefix("sec_") else {
        return Err(VaultError::NotFound);
    };
    if hex.len() != 32 || !hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return Err(VaultError::NotFound);
    }
    Ok(trimmed.to_owned())
}

fn tighten_if_present(path: &Path) {
    match goat2_engine_api::private_fs::restrict_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => {
            tracing::warn!("managed secrets metadata index permissions could not be tightened");
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod items_tests;
