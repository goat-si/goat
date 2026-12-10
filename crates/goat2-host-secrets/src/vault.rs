//! Host-managed metadata-only secrets vault (`<data_dir>/secrets`).
//!
//! Raw secret bytes are persisted in owner-only files (`0600`) via [FileSecretStore] under
//! opaque keys (`managed-secret-<id>`), while metadata descriptors live separately in
//! `<data_dir>/secrets/managed-secrets.json` (`0600`).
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
    MAX_MANAGED_SECRET_DESCRIPTION_UTF16, MAX_MANAGED_SECRET_DOMAIN_CHARS,
    MAX_MANAGED_SECRET_NAME_UTF16, MAX_MANAGED_SECRET_VALUE_BYTES, ManagedSecretEntry,
    SecretPlaintext, SecretScope, SecretSourceKind,
};
use serde::{Deserialize, Serialize};

use super::requests::Clock;
use super::store::{FileSecretStore, SecretStore, StoreError, replace_file, write_exclusive};

/// Metadata index filename inside `<data_dir>/secrets`.
const INDEX_FILENAME: &str = "managed-secrets.json";

/// Prefix for raw secret value files stored in [FileSecretStore].
const VALUE_KEY_PREFIX: &str = "managed-secret-";

/// Maximum number of host-managed secrets stored in one vault.
pub const MAX_MANAGED_SECRETS: usize = 1024;

/// Metadata index schema persisted to `<data_dir>/secrets/managed-secrets.json`.
#[derive(Debug, Default, Serialize, Deserialize)]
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
        }
    }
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

/// Owner-only host-managed secrets vault separating metadata from raw values.
pub struct ManagedSecretsVault {
    dir: PathBuf,
    index_path: PathBuf,
    store: FileSecretStore,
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
    /// Opens `<dir>` (`<data_dir>/secrets`) with owner-only permissions (`0700`).
    pub fn open(dir: impl Into<PathBuf>, clock: Clock) -> Result<Self, VaultError> {
        let dir = dir.into();
        let store = FileSecretStore::open(&dir).map_err(|e| {
            tracing::warn!(
                kind = e.kind(),
                "managed secrets vault could not open store"
            );
            VaultError::Unavailable
        })?;
        let index_path = dir.join(INDEX_FILENAME);
        tighten_if_present(&index_path);
        let dir_lock = vault_dir_lock(&dir);
        Ok(Self {
            dir,
            index_path,
            store,
            dir_lock,
            clock,
        })
    }

    /// Lists metadata-only entries sorted deterministically by name, then id.
    /// Never reads raw `.bin` secret value files.
    pub fn list(&self) -> Result<Vec<ManagedSecretEntry>, VaultError> {
        let _dir_guard = self.dir_lock.lock().unwrap_or_else(|p| p.into_inner());
        let lock = self.store.consume_lock();
        let _guard = lock.lock().unwrap_or_else(|p| p.into_inner());
        let mut entries = self.read_index()?.entries;
        sort_entries(&mut entries);
        Ok(entries)
    }

    /// Host-internal lookup of a secret's plaintext value by exact case-insensitive name.
    ///
    /// Security invariant: callers MUST pass only hardcoded allowlisted secret names (never
    /// untrusted user/agent input) and MUST keep the returned [SecretPlaintext] strictly in-memory
    /// (never logged, serialized, or returned in tool/API responses).
    pub fn read_secret_value_by_name(
        &self,
        name: &str,
    ) -> Result<Option<SecretPlaintext>, VaultError> {
        let name = validate_name(name)?;
        let _dir_guard = self.dir_lock.lock().unwrap_or_else(|p| p.into_inner());
        let lock = self.store.consume_lock();
        let _guard = lock.lock().unwrap_or_else(|p| p.into_inner());
        let index = self.read_index()?;
        let Some(entry) = index
            .entries
            .iter()
            .find(|e| e.name.eq_ignore_ascii_case(&name))
        else {
            return Ok(None);
        };
        let key = value_key(&entry.id);
        let Some(bytes) = self.store.get(&key).map_err(map_store_err)? else {
            return Ok(None);
        };
        let value = String::from_utf8(bytes).map_err(|_| VaultError::Storage)?;
        let trimmed = value.trim();
        if trimmed.is_empty() {
            return Ok(None);
        }
        Ok(Some(SecretPlaintext::new(trimmed.to_owned())))
    }

    /// Returns true if a secret with the given case-insensitive name is present in the vault
    /// without reading raw value files.
    pub fn has_secret_by_name(&self, name: &str) -> Result<bool, VaultError> {
        let name = validate_name(name)?;
        let _dir_guard = self.dir_lock.lock().unwrap_or_else(|p| p.into_inner());
        let lock = self.store.consume_lock();
        let _guard = lock.lock().unwrap_or_else(|p| p.into_inner());
        let index = self.read_index()?;
        Ok(index
            .entries
            .iter()
            .any(|e| e.name.eq_ignore_ascii_case(&name)))
    }

    /// Creates a new secret, persisting raw bytes in an owner-only `.bin` file and recording only
    /// metadata in `managed-secrets.json`.
    pub fn create(
        &self,
        input: CreateManagedSecretInput,
    ) -> Result<ManagedSecretEntry, VaultError> {
        let name = validate_name(&input.name)?;
        let domain = validate_domain(input.domain.as_deref())?;
        let description = validate_description(input.description.as_deref())?;
        validate_plaintext(&input.value)?;

        let _dir_guard = self.dir_lock.lock().unwrap_or_else(|p| p.into_inner());
        let lock = self.store.consume_lock();
        let _guard = lock.lock().unwrap_or_else(|p| p.into_inner());
        let mut index = self.read_index()?;

        if index
            .entries
            .iter()
            .any(|e| e.name.eq_ignore_ascii_case(&name))
        {
            return Err(VaultError::AlreadyExists);
        }
        if index.entries.len() >= MAX_MANAGED_SECRETS {
            return Err(VaultError::CapacityReached);
        }

        let id = new_secret_id();
        let key = value_key(&id);
        self.store
            .create(&key, input.value.as_str().as_bytes())
            .map_err(map_store_err)?;

        let created_at = goat2_engine_api::rfc3339_ms((self.clock)());
        let entry = ManagedSecretEntry {
            id: id.clone(),
            name,
            scope: input.scope,
            domain,
            project_title: None,
            description,
            source: SecretSourceKind::LocalVault,
            provider_hint: None,
            created_at,
            rotated_at: None,
            last_used_at: None,
        };
        index.entries.push(entry.clone());
        if let Err(err) = self.write_index(&index) {
            let _ = self.store.remove(&key);
            return Err(err);
        }
        Ok(entry)
    }

    /// Replaces the raw value of an existing secret and updates its `rotatedAt` timestamp.
    pub fn rotate(
        &self,
        id: &str,
        value: SecretPlaintext,
    ) -> Result<ManagedSecretEntry, VaultError> {
        let id = validate_id(id)?;
        validate_plaintext(&value)?;

        let _dir_guard = self.dir_lock.lock().unwrap_or_else(|p| p.into_inner());
        let lock = self.store.consume_lock();
        let _guard = lock.lock().unwrap_or_else(|p| p.into_inner());
        let mut index = self.read_index()?;

        let pos = index
            .entries
            .iter()
            .position(|e| e.id == id)
            .ok_or(VaultError::NotFound)?;
        let key = value_key(&id);
        let previous = self.store.get(&key).map_err(map_store_err)?;
        self.store
            .set(&key, value.as_str().as_bytes())
            .map_err(map_store_err)?;

        let rotated_at = goat2_engine_api::rfc3339_ms((self.clock)());
        index.entries[pos].rotated_at = Some(rotated_at);
        let updated = index.entries[pos].clone();
        if let Err(err) = self.write_index(&index) {
            if let Some(prev_bytes) = previous {
                let _ = self.store.set(&key, &prev_bytes);
            }
            return Err(err);
        }
        Ok(updated)
    }

    /// Revokes a secret: removes raw value bytes first (failing toward revoking), then removes its
    /// metadata record.
    pub fn revoke(&self, id: &str) -> Result<String, VaultError> {
        let id = validate_id(id)?;

        let _dir_guard = self.dir_lock.lock().unwrap_or_else(|p| p.into_inner());
        let lock = self.store.consume_lock();
        let _guard = lock.lock().unwrap_or_else(|p| p.into_inner());
        let mut index = self.read_index()?;

        let pos = index
            .entries
            .iter()
            .position(|e| e.id == id)
            .ok_or(VaultError::NotFound)?;
        let key = value_key(&id);
        self.store.remove(&key).map_err(map_store_err)?;

        index.entries.remove(pos);
        self.write_index(&index)?;
        Ok(id)
    }

    fn read_index(&self) -> Result<VaultIndexFile, VaultError> {
        match fs::read(&self.index_path) {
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

    fn write_index(&self, index: &VaultIndexFile) -> Result<(), VaultError> {
        let bytes = serde_json::to_vec_pretty(index).map_err(|_| VaultError::Storage)?;
        write_index_atomic(&self.dir, &self.index_path, &bytes).map_err(|_| {
            tracing::warn!("managed secrets metadata index could not be persisted");
            VaultError::Storage
        })
    }
}

fn new_secret_id() -> String {
    format!("sec_{}", uuid::Uuid::new_v4().simple())
}

fn value_key(id: &str) -> String {
    format!("{VALUE_KEY_PREFIX}{id}")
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

fn map_store_err(err: StoreError) -> VaultError {
    tracing::warn!(kind = err.kind(), "managed secrets store operation failed");
    if err.is_already_exists() {
        VaultError::AlreadyExists
    } else {
        VaultError::Storage
    }
}

fn tighten_if_present(path: &Path) {
    match goat2_engine_api::private_fs::restrict_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => {
            tracing::warn!("managed secrets metadata index permissions could not be tightened");
        }
        _ => {}
    }
}

fn write_index_atomic(dir: &Path, path: &Path, bytes: &[u8]) -> io::Result<()> {
    goat2_engine_api::private_fs::create_private_dir_all(dir)?;
    let tmp = dir.join(format!("{INDEX_FILENAME}.{}.tmp", uuid::Uuid::new_v4()));
    let write_res = write_exclusive(&tmp, bytes, true).and_then(|()| replace_file(&tmp, path));
    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    // Windows cannot open a folder as a file (ERROR_ACCESS_DENIED), and NTFS journals the rename.
    #[cfg(unix)]
    fs::File::open(dir)?.sync_all()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicI64, Ordering};

    use super::*;

    const CANARY_INITIAL: &str = "canary-super-secret-value-9f8e7d6c";
    const CANARY_ROTATED: &str = "canary-rotated-secret-value-1a2b3c4d";

    fn fixed_clock(start_ms: i64) -> (Clock, Arc<AtomicI64>) {
        let now = Arc::new(AtomicI64::new(start_ms));
        let handle = now.clone();
        let clock: Clock = Arc::new(move || handle.load(Ordering::SeqCst));
        (clock, now)
    }

    #[test]
    fn vault_lifecycle_is_metadata_only_and_never_leaks_canary_values() {
        let dir = tempfile::tempdir().unwrap();
        let (clock, now) = fixed_clock(1_764_637_200_000);
        let vault = ManagedSecretsVault::open(dir.path().join("secrets"), clock).unwrap();

        assert!(vault.list().unwrap().is_empty());

        let created = vault
            .create(CreateManagedSecretInput {
                name: "  STRIPE_SECRET_KEY  ".into(),
                scope: SecretScope::Webhook,
                domain: Some("api.stripe.com".into()),
                description: Some("Webhook signing key".into()),
                value: SecretPlaintext::new(CANARY_INITIAL),
            })
            .unwrap();
        assert_eq!(created.name, "STRIPE_SECRET_KEY");
        assert_eq!(created.scope, SecretScope::Webhook);
        assert_eq!(created.domain.as_deref(), Some("api.stripe.com"));
        assert_eq!(created.description.as_deref(), Some("Webhook signing key"));
        assert_eq!(created.source, SecretSourceKind::LocalVault);
        assert!(created.rotated_at.is_none());

        // Check raw value persisted privately in FileSecretStore, NEVER in managed-secrets.json.
        let store = FileSecretStore::open(dir.path().join("secrets")).unwrap();
        let stored_bytes = store.get(&value_key(&created.id)).unwrap().unwrap();
        assert_eq!(stored_bytes, CANARY_INITIAL.as_bytes());

        let index_text =
            fs::read_to_string(dir.path().join("secrets/managed-secrets.json")).unwrap();
        assert!(!index_text.contains(CANARY_INITIAL));
        assert!(
            !serde_json::to_string(&created)
                .unwrap()
                .contains(CANARY_INITIAL)
        );
        assert!(!format!("{created:?}").contains(CANARY_INITIAL));

        // List returns metadata only.
        let listed = vault.list().unwrap();
        assert_eq!(listed, vec![created.clone()]);
        assert!(
            !serde_json::to_string(&listed)
                .unwrap()
                .contains(CANARY_INITIAL)
        );

        // Rotate replaces the underlying value and stamps rotatedAt without returning the value.
        now.store(1_764_640_800_000, Ordering::SeqCst);
        let rotated = vault
            .rotate(&created.id, SecretPlaintext::new(CANARY_ROTATED))
            .unwrap();
        assert_eq!(rotated.id, created.id);
        assert!(rotated.rotated_at.is_some());
        assert_ne!(
            rotated.rotated_at.as_deref(),
            Some(created.created_at.as_str())
        );

        let rotated_bytes = store.get(&value_key(&created.id)).unwrap().unwrap();
        assert_eq!(rotated_bytes, CANARY_ROTATED.as_bytes());
        let index_after_rotate =
            fs::read_to_string(dir.path().join("secrets/managed-secrets.json")).unwrap();
        assert!(!index_after_rotate.contains(CANARY_INITIAL));
        assert!(!index_after_rotate.contains(CANARY_ROTATED));
        assert!(
            !serde_json::to_string(&rotated)
                .unwrap()
                .contains(CANARY_ROTATED)
        );

        // Revoke removes both raw secret bytes and metadata entry.
        let revoked_id = vault.revoke(&created.id).unwrap();
        assert_eq!(revoked_id, created.id);
        assert!(store.get(&value_key(&created.id)).unwrap().is_none());
        assert!(vault.list().unwrap().is_empty());
    }

    #[test]
    fn vault_error_paths_never_leak_canary_values() {
        let dir = tempfile::tempdir().unwrap();
        let (clock, _) = fixed_clock(1_764_637_200_000);
        let vault = ManagedSecretsVault::open(dir.path().join("secrets"), clock).unwrap();

        let created = vault
            .create(CreateManagedSecretInput {
                name: "EXISTING_KEY".into(),
                scope: SecretScope::Global,
                domain: None,
                description: None,
                value: SecretPlaintext::new(CANARY_INITIAL),
            })
            .unwrap();

        let dup_err = vault
            .create(CreateManagedSecretInput {
                name: "existing_key".into(),
                scope: SecretScope::Provider,
                domain: None,
                description: None,
                value: SecretPlaintext::new(CANARY_ROTATED),
            })
            .unwrap_err();
        assert_eq!(dup_err, VaultError::AlreadyExists);
        assert!(!dup_err.to_string().contains(CANARY_ROTATED));
        assert!(!format!("{dup_err:?}").contains(CANARY_ROTATED));

        for bad_name in [
            "",
            "   ",
            "../escape",
            "a/b",
            "a\\b",
            ".",
            "..",
            "bad\x00name",
        ] {
            let err = vault
                .create(CreateManagedSecretInput {
                    name: bad_name.into(),
                    scope: SecretScope::Global,
                    domain: None,
                    description: None,
                    value: SecretPlaintext::new(CANARY_INITIAL),
                })
                .unwrap_err();
            assert_eq!(err, VaultError::InvalidName);
            assert!(!err.to_string().contains(CANARY_INITIAL));
        }

        let bad_domain = vault
            .create(CreateManagedSecretInput {
                name: "DOMAIN_TEST".into(),
                scope: SecretScope::Global,
                domain: Some("has space.example".into()),
                description: None,
                value: SecretPlaintext::new(CANARY_INITIAL),
            })
            .unwrap_err();
        assert_eq!(bad_domain, VaultError::InvalidDomain);
        assert!(!bad_domain.to_string().contains(CANARY_INITIAL));

        let empty_val = vault
            .create(CreateManagedSecretInput {
                name: "EMPTY_VAL".into(),
                scope: SecretScope::Global,
                domain: None,
                description: None,
                value: SecretPlaintext::new("   "),
            })
            .unwrap_err();
        assert_eq!(empty_val, VaultError::EmptyValue);

        let huge_canary = format!(
            "{CANARY_INITIAL}{}",
            "x".repeat(MAX_MANAGED_SECRET_VALUE_BYTES)
        );
        let too_large = vault
            .create(CreateManagedSecretInput {
                name: "HUGE_VAL".into(),
                scope: SecretScope::Global,
                domain: None,
                description: None,
                value: SecretPlaintext::new(huge_canary),
            })
            .unwrap_err();
        assert_eq!(too_large, VaultError::ValueTooLarge);
        assert!(!too_large.to_string().contains(CANARY_INITIAL));

        let missing_rotate = vault
            .rotate(
                "sec_00000000000000000000000000000000",
                SecretPlaintext::new(CANARY_ROTATED),
            )
            .unwrap_err();
        assert_eq!(missing_rotate, VaultError::NotFound);
        assert!(!missing_rotate.to_string().contains(CANARY_ROTATED));

        let missing_revoke = vault
            .revoke("sec_00000000000000000000000000000000")
            .unwrap_err();
        assert_eq!(missing_revoke, VaultError::NotFound);

        let input_dbg = format!(
            "{:?}",
            CreateManagedSecretInput {
                name: "DBG".into(),
                scope: SecretScope::Global,
                domain: None,
                description: None,
                value: SecretPlaintext::new(CANARY_INITIAL),
            }
        );
        assert!(!input_dbg.contains(CANARY_INITIAL));

        // Corrupt metadata index fails closed without overwriting or leaking.
        fs::write(dir.path().join("secrets/managed-secrets.json"), b"{corrupt").unwrap();
        let corrupt_err = vault.list().unwrap_err();
        assert_eq!(corrupt_err, VaultError::Storage);
        let corrupt_rotate = vault
            .rotate(&created.id, SecretPlaintext::new(CANARY_ROTATED))
            .unwrap_err();
        assert_eq!(corrupt_rotate, VaultError::Storage);
        assert!(!corrupt_rotate.to_string().contains(CANARY_ROTATED));
    }

    #[cfg(unix)]
    #[test]
    fn vault_files_are_owner_only() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let (clock, _) = fixed_clock(1_764_637_200_000);
        let secrets_dir = dir.path().join("secrets");
        let vault = ManagedSecretsVault::open(&secrets_dir, clock).unwrap();
        let created = vault
            .create(CreateManagedSecretInput {
                name: "OWNER_ONLY_KEY".into(),
                scope: SecretScope::Global,
                domain: None,
                description: None,
                value: SecretPlaintext::new(CANARY_INITIAL),
            })
            .unwrap();

        let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&secrets_dir), 0o700);
        assert_eq!(mode(&secrets_dir.join(INDEX_FILENAME)), 0o600);
        assert_eq!(
            mode(&secrets_dir.join(format!("{}.bin", value_key(&created.id)))),
            0o600
        );
    }

    /// R-FP-5: the same on every platform, through the DACL on Windows.
    #[test]
    fn vault_files_are_private_on_every_platform() {
        use goat2_engine_api::private_fs::is_private;
        let dir = tempfile::tempdir().unwrap();
        let (clock, _) = fixed_clock(1_764_637_200_000);
        let secrets_dir = dir.path().join("secrets");
        let vault = ManagedSecretsVault::open(&secrets_dir, clock).unwrap();
        let created = vault
            .create(CreateManagedSecretInput {
                name: "OWNER_ONLY_KEY".into(),
                scope: SecretScope::Global,
                domain: None,
                description: None,
                value: SecretPlaintext::new(CANARY_INITIAL),
            })
            .unwrap();
        assert!(is_private(&secrets_dir).unwrap());
        assert!(is_private(&secrets_dir.join(INDEX_FILENAME)).unwrap());
        assert!(is_private(&secrets_dir.join(format!("{}.bin", value_key(&created.id)))).unwrap());
    }
}
