//! Persisted connector registry (`<dataDir>/connectors/<id>.json`), verifier-only `Connected`
//! onboarding transitions, and `surface_hash` widening -> `NeedsReconsent`.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use goat2_contracts::{
    CONNECTOR_INSTRUCTIONS_MAX_CHARS, ConnectorAccountRef, ConnectorHealthStatus,
    ConnectorManifestRecord, ConnectorOnboardingState, is_valid_connector_id,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Declared tool surface summary used to compute a deterministic `surface_hash`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolSurfaceDescriptor {
    pub name: String,
    pub read_only_hint: Option<bool>,
    pub destructive_hint: Option<bool>,
    pub schema_digest: String,
}

/// Computes a deterministic SHA-256 hex digest over sorted tool descriptors and allowed hosts.
pub fn compute_surface_hash(tools: &[ToolSurfaceDescriptor], allowed_hosts: &[String]) -> String {
    let mut sorted_tools = tools.to_vec();
    sorted_tools.sort_by(|a, b| a.name.cmp(&b.name));
    let mut sorted_hosts = allowed_hosts.to_vec();
    sorted_hosts.sort();
    sorted_hosts.dedup();
    let payload = serde_json::json!({
        "tools": sorted_tools,
        "allowedHosts": sorted_hosts,
    });
    let bytes = serde_json::to_vec(&payload).unwrap_or_default();
    let digest = Sha256::digest(&bytes);
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

/// Errors produced by `ConnectorRegistry`.
#[derive(Debug, thiserror::Error)]
pub enum RegistryError {
    #[error("invalid connector id: {0}")]
    InvalidId(String),
    #[error("connector not found: {0}")]
    NotFound(String),
    #[error("connector preset is not installable as an external MCP server: {0}")]
    NotInstallable(String),
    #[error("custom instructions exceed {CONNECTOR_INSTRUCTIONS_MAX_CHARS} characters")]
    InstructionsTooLong,
    #[error("connector onboarding state cannot transition to connected without host verifier")]
    VerifierRequired,
    #[error("connector is not awaiting re-consent: {0}")]
    NotNeedsReconsent(String),
    #[error("surface hash mismatch: expected {expected}, actual {actual}")]
    SurfaceHashMismatch { expected: String, actual: String },
    #[error("this connector is still being disconnected; install it again once that is done")]
    DisconnectUnfinished,
    #[error("a connector with this ID is already installed: {0}")]
    AlreadyInstalled(String),
    /// A declarative definition did not pass one of its gates.
    #[error("{0}")]
    Refused(crate::declarative::Refusal),
    #[error("io error: {0}")]
    Io(String),
}

/// Thread-safe, disk-persisted registry of personal connectors (zero raw secrets).
pub struct ConnectorRegistry {
    dir: PathBuf,
    records: Mutex<BTreeMap<String, ConnectorManifestRecord>>,
    corrupt_manifests: Mutex<BTreeSet<String>>,
}

impl ConnectorRegistry {
    /// Opens (or initializes) `<data_dir>/connectors/`. Records any unreadable or corrupt manifest
    /// files so callers can fail closed rather than silently treating corrupt connectors as unmanaged.
    pub fn open(data_dir: &Path) -> Result<Self, RegistryError> {
        let dir = data_dir.join("connectors");
        fs::create_dir_all(&dir).map_err(|e| RegistryError::Io(e.to_string()))?;
        let mut records = BTreeMap::new();
        let mut corrupt = BTreeSet::new();
        let entries = fs::read_dir(&dir).map_err(|e| RegistryError::Io(e.to_string()))?;
        for entry in entries {
            let Ok(entry) = entry else {
                corrupt.insert("<unreadable-entry>".to_owned());
                continue;
            };
            let path = entry.path();
            if path.extension().and_then(|s| s.to_str()) != Some("json") {
                continue;
            }
            let stem = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("<unknown>")
                .to_owned();
            match fs::read(&path)
                .ok()
                .and_then(|raw| serde_json::from_slice::<ConnectorManifestRecord>(&raw).ok())
            {
                Some(rec) if is_valid_connector_id(&rec.id) => {
                    records.insert(rec.id.clone(), rec);
                }
                _ => {
                    tracing::warn!(manifest = %stem, "corrupt or unreadable connector manifest detected; failing closed");
                    corrupt.insert(stem);
                }
            }
        }
        Ok(Self {
            dir,
            records: Mutex::new(records),
            corrupt_manifests: Mutex::new(corrupt),
        })
    }

    /// Returns `true` when any connector manifest file on disk failed to read or parse.
    pub fn has_corrupt_manifests(&self) -> bool {
        !self
            .corrupt_manifests
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_empty()
    }

    /// Returns `true` if `id` had a corrupt manifest file on disk when opened.
    pub fn is_corrupt(&self, id: &str) -> bool {
        self.corrupt_manifests
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(id)
    }

    /// Returns all persisted connector records sorted by ID.
    pub fn list(&self) -> Vec<ConnectorManifestRecord> {
        let guard = self.records.lock().unwrap_or_else(|e| e.into_inner());
        guard.values().cloned().collect()
    }

    /// Reads one connector record by ID.
    pub fn get(&self, id: &str) -> Option<ConnectorManifestRecord> {
        let guard = self.records.lock().unwrap_or_else(|e| e.into_inner());
        guard.get(id).cloned()
    }

    /// Every ID with a manifest file, readable or not.
    pub fn known_ids(&self) -> BTreeSet<String> {
        let mut ids: BTreeSet<String> = self
            .records
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .keys()
            .cloned()
            .collect();
        ids.extend(
            self.corrupt_manifests
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .iter()
                .cloned(),
        );
        ids
    }

    /// Inserts a record, refusing an ID that is already there. The record is never connected yet.
    pub fn insert_new(
        &self,
        record: ConnectorManifestRecord,
    ) -> Result<ConnectorManifestRecord, RegistryError> {
        if !is_valid_connector_id(&record.id) {
            return Err(RegistryError::InvalidId(record.id));
        }
        if record.onboarding_state == ConnectorOnboardingState::Connected {
            return Err(RegistryError::VerifierRequired);
        }
        let mut guard = self.records.lock().unwrap_or_else(|e| e.into_inner());
        if guard.contains_key(&record.id) || self.is_corrupt(&record.id) {
            return Err(RegistryError::AlreadyInstalled(record.id));
        }
        self.write_record(&record)?;
        guard.insert(record.id.clone(), record.clone());
        Ok(record)
    }

    /// Inserts or replaces a connector record (never allows non-verifier writes to claim `Connected`
    /// unless already `Connected` with matching surface hash).
    pub fn upsert(
        &self,
        mut record: ConnectorManifestRecord,
    ) -> Result<ConnectorManifestRecord, RegistryError> {
        if !is_valid_connector_id(&record.id) {
            return Err(RegistryError::InvalidId(record.id));
        }
        if let Some(instr) = &record.custom_instructions
            && instr.chars().count() > CONNECTOR_INSTRUCTIONS_MAX_CHARS
        {
            return Err(RegistryError::InstructionsTooLong);
        }
        let mut guard = self.records.lock().unwrap_or_else(|e| e.into_inner());
        let already_verified = guard.get(&record.id).is_some_and(|prev| {
            prev.onboarding_state == ConnectorOnboardingState::Connected
                && prev.consented_surface_hash.as_deref() == Some(record.surface_hash.as_str())
        });
        if record.onboarding_state == ConnectorOnboardingState::Connected && !already_verified {
            return Err(RegistryError::VerifierRequired);
        }
        if record.consented_surface_hash.is_some()
            && record.consented_surface_hash.as_deref() != Some(record.surface_hash.as_str())
            // Without a sign-in there is nothing to review yet. The next one reads the list and asks.
            && !matches!(
                record.onboarding_state,
                ConnectorOnboardingState::NeedsAuth | ConnectorOnboardingState::Expired
            )
        {
            record.onboarding_state = ConnectorOnboardingState::NeedsReconsent;
            record.health = ConnectorHealthStatus::NeedsReconsent;
        }
        self.write_record(&record)?;
        guard.insert(record.id.clone(), record.clone());
        Ok(record)
    }

    /// Host-only verifier transition: updates `surface_hash` after live `tools/list` verification.
    /// Never auto-consents an unconsented or widened tool surface: only transitions to `Connected`
    /// when `consented_surface_hash` already matches `observed_surface_hash`, otherwise sets
    /// `NeedsReconsent` until explicit human consent (`record_human_reconsent`).
    /// Writes to disk BEFORE mutating in-memory state so failed writes never diverge memory.
    pub fn mark_host_verified(
        &self,
        id: &str,
        observed_surface_hash: String,
    ) -> Result<ConnectorManifestRecord, RegistryError> {
        let mut guard = self.records.lock().unwrap_or_else(|e| e.into_inner());
        let Some(existing) = guard.get(id) else {
            return Err(RegistryError::NotFound(id.to_owned()));
        };
        let mut next = existing.clone();
        next.surface_hash = observed_surface_hash.clone();
        match &next.consented_surface_hash {
            Some(consented) if consented == &observed_surface_hash => {
                next.onboarding_state = ConnectorOnboardingState::Connected;
                next.health = ConnectorHealthStatus::Healthy;
                next.health_detail = None;
            }
            _ => {
                next.onboarding_state = ConnectorOnboardingState::NeedsReconsent;
                next.health = ConnectorHealthStatus::NeedsReconsent;
                next.health_detail = Some(
                    "Connector tool surface changed or has not yet been consented; human consent required."
                        .to_owned(),
                );
            }
        }
        self.write_record(&next)?;
        guard.insert(id.to_owned(), next.clone());
        Ok(next)
    }

    /// Records explicit human re-consent strictly when the connector is in `NeedsReconsent` AND
    /// its observed `surface_hash` matches `expected_surface_hash` (persisting before commit).
    pub fn record_human_reconsent(
        &self,
        id: &str,
        expected_surface_hash: &str,
    ) -> Result<ConnectorManifestRecord, RegistryError> {
        let mut guard = self.records.lock().unwrap_or_else(|e| e.into_inner());
        let Some(existing) = guard.get(id) else {
            return Err(RegistryError::NotFound(id.to_owned()));
        };
        if existing.onboarding_state != ConnectorOnboardingState::NeedsReconsent {
            return Err(RegistryError::NotNeedsReconsent(id.to_owned()));
        }
        let expected = expected_surface_hash.trim();
        if expected.is_empty() || existing.surface_hash != expected {
            return Err(RegistryError::SurfaceHashMismatch {
                expected: expected.to_owned(),
                actual: existing.surface_hash.clone(),
            });
        }
        let mut next = existing.clone();
        next.consented_surface_hash = Some(next.surface_hash.clone());
        next.onboarding_state = ConnectorOnboardingState::Connected;
        next.health = ConnectorHealthStatus::Healthy;
        next.health_detail = None;
        self.write_record(&next)?;
        guard.insert(id.to_owned(), next.clone());
        Ok(next)
    }

    /// Updates custom instructions (<= 4096 chars), persisting before committing in memory.
    pub fn set_custom_instructions(
        &self,
        id: &str,
        instructions: Option<String>,
    ) -> Result<ConnectorManifestRecord, RegistryError> {
        let cleaned = instructions
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        if let Some(ref text) = cleaned
            && text.chars().count() > CONNECTOR_INSTRUCTIONS_MAX_CHARS
        {
            return Err(RegistryError::InstructionsTooLong);
        }
        let mut guard = self.records.lock().unwrap_or_else(|e| e.into_inner());
        let Some(existing) = guard.get(id) else {
            return Err(RegistryError::NotFound(id.to_owned()));
        };
        let mut next = existing.clone();
        next.custom_instructions = cleaned;
        self.write_record(&next)?;
        guard.insert(id.to_owned(), next.clone());
        Ok(next)
    }

    /// Mutates account metadata slots (`rename`, `remove`, `set_default`, `upsert`), persisting
    /// before committing in memory.
    pub fn update_accounts(
        &self,
        id: &str,
        mutator: impl FnOnce(&mut Vec<ConnectorAccountRef>),
    ) -> Result<ConnectorManifestRecord, RegistryError> {
        let mut guard = self.records.lock().unwrap_or_else(|e| e.into_inner());
        let Some(existing) = guard.get(id) else {
            return Err(RegistryError::NotFound(id.to_owned()));
        };
        let mut next = existing.clone();
        mutator(&mut next.accounts);
        self.write_record(&next)?;
        guard.insert(id.to_owned(), next.clone());
        Ok(next)
    }

    /// Removes a connector record from disk first, then memory (never diverging on I/O failure).
    pub fn remove(&self, id: &str) -> Result<bool, RegistryError> {
        if !is_valid_connector_id(id) {
            return Err(RegistryError::InvalidId(id.to_owned()));
        }
        let mut guard = self.records.lock().unwrap_or_else(|e| e.into_inner());
        let path = self.record_path(id);
        if path.exists() {
            fs::remove_file(&path).map_err(|e| RegistryError::Io(e.to_string()))?;
        }
        let existed = guard.remove(id).is_some();
        let unreadable = self
            .corrupt_manifests
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(id);
        Ok(existed || unreadable)
    }

    fn record_path(&self, id: &str) -> PathBuf {
        self.dir.join(format!("{id}.json"))
    }

    fn write_record(&self, record: &ConnectorManifestRecord) -> Result<(), RegistryError> {
        let path = self.record_path(&record.id);
        let tmp = self
            .dir
            .join(format!(".{}.{}.tmp", record.id, uuid::Uuid::new_v4()));
        let bytes =
            serde_json::to_vec_pretty(record).map_err(|e| RegistryError::Io(e.to_string()))?;
        fs::write(&tmp, &bytes).map_err(|e| RegistryError::Io(e.to_string()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
        }
        fs::rename(&tmp, &path).map_err(|e| {
            let _ = fs::remove_file(&tmp);
            RegistryError::Io(e.to_string())
        })
    }
}
